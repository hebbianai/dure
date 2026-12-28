// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentCredentialSwitcher } from "@/components/agents/AgentCredentialSwitcher";
import { currentLang, setLang, t } from "@/lib/i18n";
import type { UsageRecentReport } from "@/lib/ipc";
import { momentLabel } from "@/lib/ui/moment";
import { parseLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { codexLogin, servedLogin } from "@/test/loginUsageFixture";

const { usageRecentMock } = vi.hoisted(() => ({ usageRecentMock: vi.fn() }));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	usageRecent: usageRecentMock,
}));

const accounts = ["work", "personal", "unknown"].map((id) => ({
	id,
	name: id,
	provider: "codex" as const,
	dir: `/fixture/${id}`,
}));
const props = {
	provider: "codex" as const,
	accounts,
	currentAccount: accounts[0],
	followsGlobal: false,
	accountBusy: false,
	disabled: false,
	disabledTitle: "Pane account",
	onSwitch: vi.fn(),
	onApplyNow: vi.fn(),
	onCancel: vi.fn(),
	onManageAccounts: vi.fn(),
};
const emptyUsage = {
	input: 0,
	output: 0,
	cacheRead: 0,
	cacheWrite: 0,
	total: 0,
	usedPercent: null,
	usedPercentWeekly: null,
	resetsAt: null,
	weeklyResetsAt: null,
	rateLimits: [],
};
const report = (workPercent = 41): UsageRecentReport => ({
	claude: emptyUsage,
	codex: { ...emptyUsage, usedPercent: 99 },
	codexAccounts: [],
	codexLogins: accounts.slice(0, 2).map((a, i) => codexLogin({
		credentialId: a.id,
		capturedAt: Date.now() / 1000,
		attemptedAt: Date.now() / 1000,
		error: null,
		rateLimits: [
			{
				limitId: "codex",
				limitName: null,
				usedPercent: null,
				usedPercentWeekly: i ? 0 : workPercent,
				resetsAt: null,
				weeklyResetsAt: Math.floor(Date.now() / 1000) + 5 * 86400,
			},
		],
	})),
});
const openMenu = () =>
	fireEvent.pointerDown(screen.getByRole("button", { name: "Pane account" }), {
		button: 0,
		ctrlKey: false,
	});
beforeEach(() => {
	usageRecentMock.mockResolvedValue(report());
	props.onSwitch.mockClear();
});
afterEach(() => {
	cleanup();
	usageRecentMock.mockReset();
});

describe("pane account usage", () => {
	describe("switch limits", () => {
		const language = currentLang();
		beforeEach(() => setLang("en"));
		afterEach(() => setLang(language));

		it.each([
			["all models", "codex", null, 100, 0, "Weekly"],
			["Claude's general week", "claude", "opus", 100, 24, "Weekly"],
			["only this model", "claude", "claude-opus-4-1", 24, 100, "Weekly · Opus"],
			["another model", "claude", "sonnet", 24, 100, null],
			["room", "claude", "opus", 24, 27, null],
		] as const)("marks the full window without blocking a pick: %s", async (_, provider, model, weekly, used, label) => {
			const now = Math.floor(Date.now() / 1000);
			const resetsAt = now + 93_600;
			const login = servedLogin("personal", {
				capturedAt: now,
				weekly: { usedPercent: weekly, resetsAt },
				modelWeekly: [{ model: "Opus", usedPercent: used, resetsAt }],
			});
			usageRecentMock.mockResolvedValue({ ...report(), claudeLogins: [login], codexLogins: [login] });
			render(<AgentCredentialSwitcher {...props} provider={provider} model={model} />);
			openMenu();
			const row = await screen.findByRole("menuitem", { name: /personal/ });
			await within(row).findByText(`${weekly}%`);
			if (label) {
				const warning = `full until ${momentLabel(resetsAt * 1000, Date.now())}`;
				expect(row.textContent).toContain(`${label} · ${warning}`);
				expect(row.querySelector(".text-status-warn")?.textContent).toBe(warning);
				expect(row.textContent?.startsWith(`personal${label} · ${warning}`)).toBe(true);
			} else {
				expect(row.textContent).not.toMatch(/full until/i);
				expect(row.querySelector(".text-status-warn")).toBeNull();
				expect(within(row).getByText(`${used}%`)).toBeTruthy();
			}
			fireEvent.click(row);
			expect(props.onSwitch).toHaveBeenCalledExactlyOnceWith("personal");
		});

		it("shows the later general reset when Opus will reset first", async () => {
			const now = Math.floor(Date.now() / 1000);
			const resetsAt = now + 4 * 86_400;
			const login = servedLogin("personal", {
				capturedAt: now,
				weekly: { usedPercent: 100, resetsAt },
				modelWeekly: [{ model: "Opus", usedPercent: 100, resetsAt: now + 86_400 }],
			});
			usageRecentMock.mockResolvedValue({ ...report(), claudeLogins: [login] });
			render(<AgentCredentialSwitcher {...props} provider="claude" model="opus" />);
			openMenu();
			const row = await screen.findByRole("menuitem", { name: /personal/ });
			await within(row).findByText(/full until/);
			expect(row.textContent).toContain(`Weekly · full until ${momentLabel(resetsAt * 1000, Date.now())}`);
			expect(row.textContent).not.toMatch(/Opus · full until/i);
		});

		it("wraps the remote model's reset time in a narrow menu", async () => {
			const now = Math.floor(Date.now() / 1000);
			const resetsAt = now + 86_400;
			const usage = parseLoginUsage(servedLogin("work", {
				capturedAt: now,
				weekly: { usedPercent: 25, resetsAt },
				modelWeekly: [{ model: "Opus 4.1", usedPercent: 100, resetsAt }],
			}).usage);
			render(<AgentCredentialSwitcher {...props} provider="claude" model="opus" hostName="build-box"
				currentAccount={undefined} accounts={[{ id: "work", name: "work", reading: { signedIn: true, usage } }]} />);
			openMenu();
			const line = await screen.findByText(/Opus 4.1 ·/);
			const time = momentLabel(resetsAt * 1000, Date.now());
			expect(line.textContent).toContain(`Opus 4.1 · full until ${time}`);
			expect(line.querySelector(".whitespace-nowrap")?.textContent).toBe(time);
			expect(line.classList.contains("whitespace-normal")).toBe(true);
			expect(line.closest(".truncate")).toBeNull();
			expect(usageRecentMock).not.toHaveBeenCalled();
		});
	});

	it("reads once on open and keeps exact account limits distinct from aggregate usage", async () => {
		render(<AgentCredentialSwitcher {...props} />);
		expect(usageRecentMock).not.toHaveBeenCalled();
		openMenu();
		const work = await screen.findByRole("menuitem", { name: /work/ });
		expect(await within(work).findByText("41%")).toBeTruthy();
		expect(
			within(screen.getByRole("menuitem", { name: /personal/ })).getByText(
				"0%",
			),
		).toBeTruthy();
		expect(
			screen.getByRole("menuitem", { name: /unknown/ }).textContent,
		).not.toContain("%");
		expect(screen.queryByText("99%")).toBeNull();
		expect(usageRecentMock).toHaveBeenCalledExactlyOnceWith(5);
		fireEvent.click(screen.getByRole("menuitem", { name: /personal/ }));
		expect(props.onSwitch).toHaveBeenCalledExactlyOnceWith("personal");
	});

	it.each([{ hostName: "Remote" }, { provider: "gemini" as const }])(
		"does not query local limits outside the supported local scope: %j",
		async (scope) => {
			render(<AgentCredentialSwitcher {...props} {...scope} />);
			openMenu();
			await screen.findByRole("menuitem", { name: /personal/ });
			expect(usageRecentMock).not.toHaveBeenCalled();
		},
	);

	it("shows what a remote backend observed of its logins, never this computer's readings (#1432)", async () => {
		const nowMs = Date.now();
		const window = (usedPercent: number) => ({
			usedPercent,
			resetsAtMs: nowMs + 2 * 3_600_000,
		});
		const usage = {
			capturedAtMs: nowMs,
			fiveHour: window(63),
			weekly: null,
			modelWeekly: [],
			otherWindows: [],
			groupWindows: [],
			quotaGroups: [],
			separateLimits: [],
			credits: null,
			resetWindows: [],
			source: null,
			usageResetsAvailable: null,
			lastCheck: null,
		};
		render(
			<AgentCredentialSwitcher
				{...props}
				hostName="build-box"
				accounts={[
					{ id: "work", name: "work", reading: { signedIn: true, usage } },
					{ id: "home", name: "home", reading: { signedIn: false, usage: null } },
				]}
				currentAccount={undefined}
			/>,
		);
		openMenu();
		const work = await screen.findByRole("menuitem", { name: /work/ });
		expect(within(work).getByText("63%")).toBeTruthy();
		expect(
			screen.getByRole("menuitem", { name: /home/ }).textContent,
		).toContain(t("agents.status.signedOut"));
		expect(usageRecentMock).not.toHaveBeenCalled();
	});

	it("takes only 'signed out' from this computer's backend: the numbers stay this computer's (#2658)", async () => {
		const nowMs = Date.now();
		const usage = {
			capturedAtMs: nowMs,
			fiveHour: { usedPercent: 63, resetsAtMs: nowMs + 2 * 3_600_000 },
			weekly: null,
			modelWeekly: [],
			otherWindows: [],
			groupWindows: [],
			quotaGroups: [],
			separateLimits: [],
			credits: null,
			resetWindows: [],
			source: null,
			usageResetsAvailable: null,
			lastCheck: null,
		};
		render(
			<AgentCredentialSwitcher
				{...props}
				accounts={[
					{ ...accounts[0], reading: { signedIn: true, usage } },
					{ ...accounts[1], reading: { signedIn: false, usage: null } },
					{ ...accounts[2], reading: { signedIn: null, usage: null } },
				]}
			/>,
		);
		openMenu();
		const work = await screen.findByRole("menuitem", { name: /work/ });
		expect(await within(work).findByText("41%")).toBeTruthy();
		expect(within(work).queryByText("63%")).toBeNull();
		expect(
			screen.getByRole("menuitem", { name: /personal/ }).textContent,
		).toContain(t("agents.status.signedOut"));
		// Nobody could check it: it shows what was known, as before.
		const unknown = screen.getByRole("menuitem", { name: /unknown/ }).textContent;
		expect(unknown).not.toContain(t("agents.status.signedOut"));
		expect(unknown).not.toContain(t("usage.account.notCheckedYet"));
		expect(usageRecentMock).toHaveBeenCalledExactlyOnceWith(5);
	});

	describe("a remote backend's logins (#1432)", () => {
		const remote = {
			...props,
			hostName: "build-box",
			currentAccount: undefined,
			onManageAccounts: undefined,
			signIn: { add: vi.fn(), again: vi.fn() },
		};
		const signedOut = { signedIn: false, usage: null };

		beforeEach(() => {
			remote.signIn.add.mockReset();
			remote.signIn.again.mockReset();
		});

		it.each([[[]], [[{ id: "work", name: "work", reading: signedOut }]]])(
			"adds an account there, whatever it already has: %j (#2298)",
			async (accounts) => {
				render(<AgentCredentialSwitcher {...remote} accounts={accounts} />);
				openMenu();
				fireEvent.click(
					await screen.findByRole("menuitem", { name: t("agents.account.add") }),
				);
				expect(remote.signIn.add).toHaveBeenCalledOnce();
			},
		);

		it("signs in again only the login its backend offers that for (#2298)", async () => {
			const again = vi.fn();
			remote.signIn.again.mockImplementation((account) =>
				account.reading?.signedIn === false ? again : undefined,
			);
			render(
				<AgentCredentialSwitcher
					{...remote}
					accounts={[
						{ id: "work", name: "work", reading: signedOut },
						{ id: "home", name: "home", reading: { signedIn: true, usage: null } },
					]}
				/>,
			);
			openMenu();
			await screen.findByRole("menu");
			const offered = (account: string) =>
				screen.queryByRole("menuitem", {
					name: t("agents.chat.recovery.signInTo", { account }),
				});
			expect(offered("home")).toBeNull();
			fireEvent.click(offered("work") as HTMLElement);
			expect(again).toHaveBeenCalledOnce();
			expect(props.onSwitch).not.toHaveBeenCalled();
		});

		it("gives every row a status line and never shows a bare ID as a name", async () => {
			render(
				<AgentCredentialSwitcher
					{...remote}
					accountsChecking
					accounts={[
						{ id: "acc-Hzk7OFil", name: "acc-Hzk7OFil", unnamed: true, reading: { signedIn: null, usage: null } },
						{ id: "claude-new", name: "new" },
					]}
				/>,
			);
			openMenu();
			const unnamed = await screen.findByRole("menuitem", {
				name: new RegExp(t("agents.account.unnamedLogin")),
			});
			expect(unnamed.textContent).toContain("acc-Hzk7OFil");
			expect(unnamed.textContent).toContain(t("usage.account.notCheckedYet"));
			// Not observed yet while the backend is still checking.
			expect(
				screen.getByRole("menuitem", { name: /new/ }).textContent,
			).toContain(t("common.checking"));
		});

		it("shows when a sign-in ends once within a week on the account menu", async () => {
			const soonMs = Date.now() + 3 * 24 * 60 * 60 * 1000;
			const farMs = Date.now() + 10 * 24 * 60 * 60 * 1000;
			const expected = t("agents.status.signInEnds", {
				date: new Intl.DateTimeFormat(currentLang(), {
					month: "long",
					day: "numeric",
				}).format(new Date(soonMs)),
			});
			render(
				<AgentCredentialSwitcher
					{...remote}
					accounts={[
						{
							id: "work",
							name: "work",
							reading: { signedIn: true, loginExpiresAtMs: soonMs, usage: null },
						},
						{
							id: "fresh",
							name: "fresh",
							reading: { signedIn: true, loginExpiresAtMs: farMs, usage: null },
						},
						{
							id: "out",
							name: "out",
							reading: {
								signedIn: false,
								loginExpiresAtMs: soonMs,
								usage: null,
							},
						},
					]}
				/>,
			);
			openMenu();
			const workRow = await screen.findByRole("menuitem", { name: /work/ });
			expect(workRow.textContent).toContain(expected);
			expect(
				screen.getByRole("menuitem", { name: /fresh/ }).textContent,
			).not.toContain(expected);
			expect(
				screen.getByRole("menuitem", { name: /out/ }).textContent,
			).not.toContain(expected);
		});

		it("keeps the host's name whole when it can't be read, and offers to read it again", async () => {
			const retry = vi.fn();
			render(
				<AgentCredentialSwitcher
					{...remote}
					accounts={[]}
					accountsFailure={{ retry }}
				/>,
			);
			openMenu();
			const menu = await screen.findByRole("menu");
			const host = within(menu).getByText("build-box", {
				selector: ".whitespace-nowrap",
			});
			expect(host).toBeTruthy();
			// Adding an account doesn't wait for the list: the backend refuses a
			// name it already has.
			expect(
				within(menu).getByRole("menuitem", { name: t("agents.account.add") }),
			).toBeTruthy();
			fireEvent.click(
				within(menu).getByRole("menuitem", { name: t("common.retry") }),
			);
			expect(retry).toHaveBeenCalledOnce();
		});
	});

	it("sums an Antigravity account up by the group with the most room, at its fullest quota, in one line", async () => {
		const now = Math.floor(Date.now() / 1000);
		const quota = (group: string, window: string, usedPercent: number) => ({
			group,
			window,
			usedPercent,
			resetsAt: now + 3 * 86_400,
		});
		const agy = [{ id: "agy-work", name: "agy-work", provider: "antigravity" as const, dir: "/fixture/agy" }];
		usageRecentMock.mockResolvedValue({
			...report(),
			antigravityLogins: [
				servedLogin("agy-work", {
					capturedAt: now,
					groupWindows: [
						quota("Gemini Models", "5h", 23),
						quota("Gemini Models", "weekly", 41),
						quota("Claude and GPT models", "weekly", 100),
					],
				}),
			],
		});
		render(
			<AgentCredentialSwitcher
				{...props}
				provider="antigravity"
				accounts={agy}
				currentAccount={agy[0]}
			/>,
		);
		openMenu();
		const work = await screen.findByRole("menuitem", { name: /agy-work/ });
		await waitFor(() =>
			expect(work.textContent).toMatch(/Gemini Models · (Weekly|주간) · 41% · (resets in |3일)/),
		);
		expect(work.textContent).not.toContain("23%");
		expect(work.textContent).not.toContain("Claude and GPT models");
	});

	it("leaves account selection usable when usage cannot be loaded", async () => {
		usageRecentMock.mockRejectedValue(new Error("usage unavailable"));
		render(<AgentCredentialSwitcher {...props} />);
		openMenu();
		fireEvent.click(await screen.findByRole("menuitem", { name: /personal/ }));
		await act(async () => {});
		expect(props.onSwitch).toHaveBeenCalledExactlyOnceWith("personal");
	});

	it("ignores an earlier menu's late response after reopening", async () => {
		let resolveEarlier!: (value: UsageRecentReport) => void;
		usageRecentMock.mockReturnValueOnce(
			new Promise<UsageRecentReport>((resolve) => {
				resolveEarlier = resolve;
			}),
		);
		render(<AgentCredentialSwitcher {...props} />);
		openMenu();
		fireEvent.keyDown(await screen.findByRole("menu"), { key: "Escape" });
		await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
		openMenu();
		expect(await screen.findByText("41%")).toBeTruthy();
		await act(async () => resolveEarlier(report(73)));
		expect(screen.getByText("41%")).toBeTruthy();
		expect(screen.queryByText("73%")).toBeNull();
		expect(usageRecentMock).toHaveBeenCalledTimes(2);
	});
});
