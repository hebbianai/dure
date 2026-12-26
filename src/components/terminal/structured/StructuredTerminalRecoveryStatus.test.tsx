// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import {
	ManagedCreateRejectedError,
	ManagedCreateRetrySameError,
} from "@/lib/hmux/managed/managedCreateResolution";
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
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.continuesBody", { name: "resumed" }),
	);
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

const CONFLICT =
	"hmux_managed_conversation_writer_conflict: provider claude conversation is already reserved by managed session w/s";
const resumeButton = () =>
	screen.queryByRole("button", { name: t("terminal.recovery.resume") });

it("offers nothing while the other session's Host has not answered, then Resume only if nobody holds the conversation", async () => {
	const resume = vi.fn(async () => {});
	const ended = (checkingContinuation: boolean) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:checking"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:checking",
				automatic: true,
				checkingContinuation,
				resume,
			}}
		/>
	);
	const view = render(ended(true));
	await act(async () => {});
	expect(resumeButton()).toBeNull();
	expect(screen.getByRole("status").textContent).toBe(
		t("sessions.recovery.ended"),
	);
	expect(paneActionSnapshot("agent:checking")?.actions).toEqual([]);
	expect(resume).not.toHaveBeenCalled();

	await act(async () => view.rerender(ended(false)));
	expect(resume).toHaveBeenCalledOnce();
});

it("takes Resume away once a click learns that another session holds the conversation", async () => {
	const close = vi.fn();
	const resume = vi.fn(async () => {
		throw new ManagedCreateRejectedError(
			"hmux_managed_conversation_writer_conflict",
			CONFLICT,
		);
	});
	const show = vi.fn();
	const ended = (continues: boolean) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:held"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:held",
				resume,
				close,
				...(continues ? { continuation: { agentName: "claude-1", show } } : {}),
			}}
		/>
	);
	const view = render(ended(false));
	await act(async () => resumeButton()?.click());
	expect(resumeButton()).toBeNull();
	// A sentence for the person; the code is in the details they can copy.
	const said = screen.getByRole("status").textContent;
	expect(said).toBe(t("terminal.recovery.heldElsewhere"));
	expect(said).not.toContain("hmux_managed");
	expect(paneActionSnapshot("agent:held")?.actions).toEqual(["close"]);
	screen.getByRole("button", { name: t("common.close") }).click();
	expect(close).toHaveBeenCalledOnce();

	// Once the app knows that session's Agent, the way there replaces it.
	await act(async () => view.rerender(ended(true)));
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.continuesBody", { name: "claude-1" }),
	);
	expect(resumeButton()).toBeNull();

	// That Agent ends too: nothing holds the conversation any more.
	await act(async () => view.rerender(ended(false)));
	expect(screen.getByRole("status").textContent).toBe(
		t("sessions.recovery.ended"),
	);
	expect(resumeButton()).toBeTruthy();
});

it("keeps Resume for a refusal that a retry can fix", async () => {
	const resume = vi
		.fn()
		.mockRejectedValueOnce(
			new ManagedCreateRetrySameError(
				"create_retryable",
				"session_checkout_store_busy",
				"busy",
			),
		)
		.mockResolvedValue(undefined);
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:busy"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:busy",
				resume,
			}}
		/>,
	);
	await act(async () => resumeButton()?.click());
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.resumeBusy"),
	);
	await act(async () => resumeButton()?.click());
	expect(resume).toHaveBeenCalledTimes(2);
});

it("offers no Resume while a session the app could not list holds the conversation, then Resume", async () => {
	const resume = vi.fn(async () => {});
	const ended = (heldElsewhere: boolean) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:known-held"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:known-held",
				heldElsewhere,
				resume,
				close: vi.fn(),
			}}
		/>
	);
	const view = render(ended(true));
	await act(async () => {});
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.heldElsewhere"),
	);
	expect(paneActionSnapshot("agent:known-held")?.actions).toEqual(["close"]);
	expect(resumeButton()).toBeNull();
	await act(async () => view.rerender(ended(false)));
	expect(resumeButton()).toBeTruthy();
	expect(resume).not.toHaveBeenCalled();
});

it("forgets a held-elsewhere resume refusal once a later check reports nobody holds it (#2416)", async () => {
	const resume = vi
		.fn()
		.mockRejectedValueOnce(
			new ManagedCreateRejectedError(
				"hmux_managed_conversation_writer_conflict",
				CONFLICT,
			),
		)
		.mockResolvedValue(undefined);
	const ended = (continuationCheckRevision: number) => (
		<StructuredTerminalRecoveryStatus
			paneId="agent:refusal-clears"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:refusal-clears",
				heldElsewhere: false,
				continuationCheckRevision,
				resume,
				close: vi.fn(),
			}}
		/>
	);
	const view = render(ended(1));
	await act(async () => resumeButton()?.click());
	expect(resumeButton()).toBeNull();
	expect(screen.getByRole("status").textContent).toBe(
		t("terminal.recovery.heldElsewhere"),
	);

	// A later ledger read confirms the competing start failed and nobody holds it.
	await act(async () => view.rerender(ended(2)));
	expect(screen.getByRole("status").textContent).toBe(
		t("sessions.recovery.ended"),
	);
	expect(resumeButton()).toBeTruthy();
});

it("offers Open in Sessions when a running unlisted session holds the conversation (#2415)", async () => {
	const openHeldSession = vi.fn();
	const close = vi.fn();
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:open-sessions"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:open-sessions",
				heldElsewhere: true,
				openHeldSession,
				close,
				resume: vi.fn(async () => {}),
			}}
		/>,
	);
	await act(async () => {});
	expect(resumeButton()).toBeNull();
	expect(paneActionSnapshot("agent:open-sessions")?.actions).toEqual([
		"open_in_sessions",
		"close",
	]);
	screen.getByRole("button", { name: t("terminal.recovery.openInSessions") }).click();
	expect(openHeldSession).toHaveBeenCalledOnce();
	expect(close).not.toHaveBeenCalled();
});

it("offers the sign-in, and still no Resume, for a session that never began a conversation (#4173)", async () => {
	const resume = vi.fn(async () => {});
	const signIn = vi.fn();
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:unresumable"
			error="session_exited"
			signInRequired
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:unresumable",
				unresumable: true,
				signIn: { signIn },
				resume,
				close: vi.fn(),
			}}
		/>,
	);
	await act(async () => {});
	expect(resumeButton()).toBeNull();
	expect(paneActionSnapshot("agent:unresumable")?.actions).toEqual(["sign_in", "close"]);
	await act(async () =>
		screen.getByRole("button", { name: t("agents.chat.recovery.signIn") }).click(),
	);
	expect(signIn).toHaveBeenCalledOnce();
	expect(resume).not.toHaveBeenCalled();
});

it("offers Close without Resume when an ended session cannot be resumed (#2181)", async () => {
	const resume = vi.fn(async () => {});
	const close = vi.fn();
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:unresumable"
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				intent: "resume",
				context: "pane=agent:unresumable",
				unresumable: true,
				automatic: true,
				resume,
				close,
			}}
		/>,
	);
	await act(async () => {});
	expect(screen.getByRole("status").textContent).toBe(
		t("sessions.recovery.ended"),
	);
	expect(resumeButton()).toBeNull();
	expect(paneActionSnapshot("agent:unresumable")?.actions).toEqual(["close"]);
	await act(async () =>
		screen.getByRole("button", { name: t("common.close") }).click(),
	);
	expect(close).toHaveBeenCalledOnce();
	expect(resume).not.toHaveBeenCalled();
});

it.each([
	["remote_hmux_session_not_found", "terminal.recovery.sessionEndUnconfirmed"],
	["hmux_managed_conversation_writer_conflict: owner", "terminal.recovery.heldElsewhere"],
	["managed_exited_conversation_recovery_required", "terminal.recovery.sessionEndUnconfirmed"],
	["ssh: connection refused", undefined],
])("says why an SSH Agent's Resume failed: %s", async (cause, sentence) => {
	const recovery = {
		ownerKey: "fixture-remote",
		intent: "resume" as const,
		context: "pane=agent:remote",
		resume: async () => {
			throw new Error(cause);
		},
	};
	const press = () =>
		act(async () =>
			screen.getByRole("button", { name: t("terminal.recovery.resume") }).click(),
		);
	const view = render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:remote"
			error="session_exited"
			attachRecovery={{ ...recovery, remote: true }}
		/>,
	);
	await press();
	const status = screen.getByRole("status").textContent;
	expect(status).toContain(t("terminal.recovery.startFailed"));
	expect(status).toContain(sentence ? t(sentence) : cause);
	expect(status).not.toContain(t("terminal.recovery.resumeFailed"));
	view.unmount();

	// One on this computer keeps its cause in the details.
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:local"
			error="session_exited"
			attachRecovery={recovery}
		/>,
	);
	await press();
	expect(screen.getByRole("status").textContent).toContain(
		t("terminal.recovery.resumeFailed"),
	);
});

it("shows a failed first start's cause in the pane body after Resume from Spaces and after Reconnect", async () => {
	const healthId = hmuxPaneHealthId(undefined, "agent:first-start");
	const missingCli = "Claude Code isn't installed on Build box.";
	const startSession = vi.fn(async (): Promise<boolean> => {
		throw new Error("Claude Code still missing on Build box.");
	});
	render(
		<StructuredTerminalRecoveryStatus
			paneId="agent:first-start"
			error="remote_hmux_session_not_found"
			attachRecovery={{
				ownerKey: "fixture-first-start",
				intent: "reconnect",
				context: "pane=agent:first-start",
				resume: async () => startSession(),
				startSession,
			}}
		/>,
	);
	let recovery!: HmuxPaneRecovery;
	act(() => {
		recovery = beginHmuxPaneRecovery(healthId, "first_start");
	});
	act(() => recovery.fail(missingCli));

	// Failed Resume from Spaces shows the localized sentence with the cause
	// muted beneath, without requiring hover or Reconnect (#2392).
	const status = screen.getByRole("status").textContent;
	expect(status).toContain(t("terminal.recovery.reconnectFailed"));
	expect(status).toContain(missingCli);

	// Reconnect failing shows the new cause in the pane body too.
	await act(async () =>
		screen
			.getByRole("button", { name: t("terminal.recovery.reconnect") })
			.click(),
	);
	const afterReconnect = screen.getByRole("status").textContent;
	expect(afterReconnect).toContain(t("terminal.recovery.reconnectFailed"));
	expect(afterReconnect).toContain("Claude Code still missing on Build box.");
	act(() => clearHmuxPaneHealth(healthId));
});
