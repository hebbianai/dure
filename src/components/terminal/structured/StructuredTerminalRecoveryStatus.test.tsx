// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ManagedCreateRetrySameError } from "@/lib/hmux/managed/managedCreateResolution";
import { t } from "@/lib/i18n";
import {
	beginHmuxPaneRecovery,
	clearHmuxPaneHealth,
	type HmuxPaneRecovery,
	publishHmuxPaneHealthObservation,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { paneActionSnapshot } from "@/lib/workspace/pane/paneActionRegistry";
import { SessionRegion } from "@/components/terminal/SessionRegion";
import { StructuredTerminalRecoveryStatus } from "./StructuredTerminalRecoveryStatus";

afterEach(cleanup);

it.each(["committed", "failed"])(
	"waits for the owning replacement before automatic Resume (%s)",
	async (outcome) => {
		const resume = vi.fn(async () => {});
		const attachRecovery = {
			intent: "resume" as const,
			ownerKey: "fixture-runtime",
			context: "pane=agent:replacing",
			resume,
			automatic: true,
			transitioning: true,
		};
		const view = render(
			<StructuredTerminalRecoveryStatus
				paneId="agent:replacing"
				error="session_exited"
				attachRecovery={attachRecovery}
			/>,
		);
		expect(screen.queryByRole("status")).toBeNull();
		expect(screen.queryByText(t("terminal.recovery.title"))).toBeNull();
		expect(resume).not.toHaveBeenCalled();
		expect(paneActionSnapshot("agent:replacing")?.actions).toEqual([]);
		await act(async () =>
			view.rerender(
				<StructuredTerminalRecoveryStatus
					paneId="agent:replacing"
					error={outcome === "failed" ? "session_exited" : undefined}
					attachRecovery={{ ...attachRecovery, transitioning: false }}
				/>,
			),
		);
		expect(resume).toHaveBeenCalledTimes(outcome === "failed" ? 1 : 0);
	},
);

it("docks below the session, at the same height while it is reopened, and frees the dock after", async () => {
	let finish!: () => void;
	const resume = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
	const pane = (error: string | undefined) => (
		<SessionRegion>
			<p>last screen</p>
			<StructuredTerminalRecoveryStatus
				paneId="agent:docked"
				error={error}
				attachRecovery={{
					intent: "resume" as const,
					ownerKey: "fixture-runtime",
					context: "pane=agent:docked",
					resume,
				}}
			/>
		</SessionRegion>
	);
	const view = render(pane("session_exited"));
	const region = view.container.firstElementChild as HTMLElement;
	const [session, dock] = [...region.children] as HTMLElement[];
	// Its own row: the last screen stays, and nothing lies over it.
	expect(region.hasAttribute("data-docked")).toBe(true);
	expect(session?.textContent).toBe("last screen");
	expect(dock?.textContent).toContain(t("sessions.recovery.ended"));
	expect(view.container.querySelector(".absolute, .fixed")).toBeNull();

	await act(async () =>
		screen.getByRole("button", { name: t("terminal.recovery.resume") }).click(),
	);
	expect(dock?.textContent).toBe(t("terminal.recovery.resuming"));
	expect(session?.textContent).toBe("last screen");
	await act(async () => finish());

	view.rerender(pane(undefined));
	expect(dock?.childElementCount).toBe(0);
	expect(region.hasAttribute("data-docked")).toBe(false);
});

it("says that the session is being reopened to the person who asked for it, and not for another replacement", async () => {
	const status = (transitioning: boolean) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:asked"
			error="session_exited"
			attachRecovery={{
				intent: "resume" as const,
				ownerKey: "fixture-runtime",
				context: "pane=agent:asked",
				resume: () => new Promise(() => {}),
				transitioning,
			}}
		/>
	);
	const view = render(status(true));
	expect(screen.queryByRole("status")).toBeNull();
	view.rerender(status(false));
	await act(async () =>
		screen.getByRole("button", { name: t("terminal.recovery.resume") }).click(),
	);
	// The pane's owner marks the replacement as running from here.
	view.rerender(status(true));
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.resuming"),
	);
});

it.each([
	{
		cause: new ManagedCreateRetrySameError(
			"create_retryable",
			"session_checkout_store_busy",
			"store is busy during prepare_session_checkout",
		),
		shown: "terminal.recovery.resumeBusy",
		hidden: "terminal.recovery.resumeFailed",
	},
	{
		cause: new Error("store is busy during prepare_session_checkout"),
		shown: "terminal.recovery.resumeFailed",
		hidden: "terminal.recovery.resumeBusy",
	},
])(
	"a refused automatic Resume says why ($shown) and keeps the raw cause in the details",
	async ({ cause, shown, hidden }) => {
		const resume = vi.fn(async () => {
			throw cause;
		});
		render(
			<StructuredTerminalRecoveryStatus
				paneId="agent:busy"
				error="session_exited"
				attachRecovery={{
					intent: "resume" as const,
					ownerKey: "fixture-runtime",
					context: "pane=agent:busy",
					resume,
					automatic: true,
					transitioning: false,
				}}
				placement="pane"
			/>,
		);
		expect(await screen.findByText(t(shown))).toBeTruthy();
		expect(screen.queryByText(t(hidden))).toBeNull();
		expect(resume).toHaveBeenCalledOnce();
		expect(screen.queryByText(/store is busy/)).toBeNull();
		await act(async () =>
			screen.getByRole("button", { name: t("common.viewErrorDetails") }).click(),
		);
		expect(
			screen.getByText(/store is busy during prepare_session_checkout/).textContent,
		).toContain("session_exited");
	},
);

it("says the session is being reopened while the app does that itself, and offers nothing beside it", async () => {
	const resume = vi.fn(async () => {});
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:unattended"
			error="session_exited"
			attachRecovery={{
				intent: "resume" as const,
				ownerKey: "fixture-runtime",
				context: "pane=agent:unattended",
				resume,
			}}
		/>,
	);
	const healthId = hmuxPaneHealthId(undefined, "agent:unattended");
	const actions = () => [...(paneActionSnapshot("agent:unattended")?.actions ?? [])];
	const resumeButton = () =>
		screen.queryByRole("button", { name: t("terminal.recovery.resume") });
	// The attachment's own retries change nothing here: nobody else is at it.
	act(() =>
		publishHmuxPaneHealthObservation(healthId, {
			kind: "connection",
			state: "recovering",
			reason: "transport_closed",
		}),
	);
	expect(resumeButton()).toBeTruthy();
	expect(actions()).toEqual(["resume"]);

	let recovery!: HmuxPaneRecovery;
	act(() => {
		recovery = beginHmuxPaneRecovery(healthId, "automatic_reboot_recovery");
	});
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.resuming"),
	);
	expect(screen.queryByRole("button")).toBeNull();
	expect(actions()).toEqual([]);

	act(() => recovery.fail("automatic_reboot_recovery_failed"));
	expect(resumeButton()).toBeTruthy();
	expect(actions()).toEqual(["resume"]);
	expect(resume).not.toHaveBeenCalled();
	act(() => clearHmuxPaneHealth(healthId));
});

it("a sign-in exit does not self-heal and offers the pane's sign-in recovery", async () => {
	const resume = vi.fn(async () => {});
	const signIn = vi.fn();
	const switchAccount = vi.fn();
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:sign-in"
			error="Managed provider exited with status 1 at its sign-in screen."
			signInRequired
			attachRecovery={{
				intent: "start_fresh" as const,
				ownerKey: "fixture-runtime",
				context: "pane=agent:sign-in",
				resume,
				automatic: true,
				transitioning: false,
				signIn: { accountName: "Work", signIn, switchAccount },
			}}
		/>,
	);
	// Starting the same signed-out account again would park on the same
	// sign-in screen, so the one-shot self-heal stays off.
	expect(resume).not.toHaveBeenCalled();
	expect(
		screen.getByText(t("terminal.recovery.signInBody", { account: "Work" })),
	).toBeTruthy();
	expect(paneActionSnapshot("agent:sign-in")?.actions).toEqual(
		expect.arrayContaining(["start_fresh", "sign_in", "switch_account"]),
	);
	await act(async () =>
		screen.getByRole("button", { name: t("agents.chat.recovery.signIn") }).click(),
	);
	expect(signIn).toHaveBeenCalledOnce();
	await act(async () =>
		screen
			.getByRole("button", { name: t("agents.chat.recovery.chooseAccount") })
			.click(),
	);
	expect(switchAccount).toHaveBeenCalledOnce();
	expect(resume).not.toHaveBeenCalled();
});

it("a sign-in exit without pane recovery still skips self-healing", () => {
	const resume = vi.fn(async () => {});
	render(
		<StructuredTerminalRecoveryStatus
			paneId="terminal:sign-in"
			error="Managed provider exited at its sign-in screen."
			signInRequired
			attachRecovery={{
				intent: "start_fresh" as const,
				ownerKey: "fixture-runtime",
				context: "pane=terminal:sign-in",
				resume,
				automatic: true,
				transitioning: false,
			}}
		/>,
	);
	expect(resume).not.toHaveBeenCalled();
	expect(screen.getByText(t("terminal.recovery.signInBodyUnnamed"))).toBeTruthy();
	expect(
		screen.queryByRole("button", { name: t("agents.chat.recovery.signIn") }),
	).toBeNull();
});

it("offers the running Agent that holds the conversation instead of any way to resume", async () => {
	const resume = vi.fn(async () => {});
	const show = vi.fn();
	const attachRecovery = {
		intent: "resume" as const,
		ownerKey: "fixture-runtime",
		context: "pane=agent:continued",
		resume,
		automatic: true,
		worktree: {
			path: "/repo/.worktrees/gone",
			branch: "agent/gone",
			inspect: async () => "missing" as const,
			recreate: vi.fn(),
		},
		signIn: { signIn: vi.fn(), switchAccount: vi.fn() },
	};
	const status = (continues: boolean) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:continued"
			error="session_exited"
			signInRequired
			attachRecovery={{
				...attachRecovery,
				...(continues ? { continuation: { agentName: "resumed", show } } : {}),
			}}
		/>
	);
	const actions = () => [...(paneActionSnapshot("agent:continued")?.actions ?? [])];
	const view = render(status(true));
	await act(async () => {});
	expect(
		screen.getByText(t("terminal.recovery.continuesBody", { name: "resumed" })),
	).toBeTruthy();
	expect(screen.getAllByRole("button").map((button) => button.getAttribute("aria-label") ?? button.textContent)).toEqual([
		t("terminal.recovery.showAgent", { name: "resumed" }),
		t("common.copyErrorDetails"),
		t("common.viewErrorDetails"),
	]);
	expect(actions()).toEqual(["show_agent"]);
	await act(async () =>
		screen
			.getByRole("button", {
				name: t("terminal.recovery.showAgent", { name: "resumed" }),
			})
			.click(),
	);
	expect(show).toHaveBeenCalledOnce();

	// The other Agent ended, so this pane can resume again.
	await act(async () => view.rerender(status(false)));
	expect(
		screen.getByRole("button", {
			name: t("terminal.recovery.resumeWithoutWorktree"),
		}),
	).toBeTruthy();
	expect(actions()).toContain("resume");
	expect(resume).not.toHaveBeenCalled();
});
