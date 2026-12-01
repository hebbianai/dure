/**
 * The one way the desktop opens a new terminal pane.
 *
 * A request names what the pane runs (a local shell, a shell on one SSH host,
 * or whatever the last focused content implies) and `openTerminal` opens it on
 * a mounted Dockview. Callers address a Space through `openTerminalPanel`
 * (mounted only) or `withDesktopDockview` (reveal, then wait for the mount).
 *
 * Local creation is managed-first with a standalone fallback and never a raw
 * PTY (`createLocalTerminal`). The UI entry coalesces retries and StrictMode
 * remounts by the reserved session id and shows one failure notice per
 * creation; the CLI receipt path awaits the same ladder and reports its error.
 * Every SSH pane is created by `openRemoteHmuxTerminal`, which also records
 * `ssh_session_opened` once the pane is mounted.
 */

import type { DockviewApi } from "dockview-react";
import { nanoid } from "nanoid";
import { openRemoteHmuxTerminalDetached } from "@/lib/hmux/remote/remoteHmuxTerminalSession";
import {
	createStandaloneOnce,
	hmuxManagedShellReady,
	hmuxStandaloneReady,
} from "@/lib/hmux/standalone/hmuxStandaloneRollout";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { createHmuxManagedShellTerminalOn } from "@/lib/sessions/managed/managedShellTerminal";
import {
	type HmuxManagedPaneBindingV1,
	type HmuxStandalonePaneBindingV1,
	hmuxLocalBinding,
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { showErrorToast } from "@/lib/toast";
import { findTerminalPanel } from "@/lib/workspace/dock/dockPanelParameters";
import {
	getDockview,
	registeredDesktopIdFor,
} from "@/lib/workspace/dock/dockRegistry";
import {
	autoSplitPosition,
	rightRailPosition,
} from "@/lib/workspace/dock/gridPanePlacement";
import { createHmuxStandaloneTerminalOn } from "@/lib/workspace/dock/standaloneShellTerminal";
import type { FocusContext } from "@/lib/workspace/focusContext";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import { createPaneId } from "@/lib/workspace/pane/paneIdentity";
import { addPanePreservingSizes } from "@/lib/workspace/pane/paneMutationSizing";
import {
	type PanelPosition,
	placementOptions,
} from "@/lib/workspace/pane/panePlacement";
import { useStore } from "@/store";
import type { SshHostConfig } from "@/types";

interface LocalTerminalSpec {
	readonly kind: "local";
	readonly cwd?: string;
	/** Reserved creation identity. Requests with the same id share one
	 * creation (retries, StrictMode remounts); a fresh id when omitted. */
	readonly sessionId?: string;
}

interface SshTerminalSpec {
	readonly kind: "ssh";
	readonly hostId: string;
	/** Tab title and failure-notice name; the registered host's by default. */
	readonly hostName?: string;
	readonly cwd?: string;
	/** One-shot command typed into the remote shell before the pane shows
	 * (command panes: remote login, setup). */
	readonly commandLine?: string;
	readonly title?: string;
}

/** What a new terminal pane runs. A pane split target is one. */
export type TerminalSpec = LocalTerminalSpec | SshTerminalSpec;

/** A spec, or "where the user last was": the last focused content's SSH host
 * shell or local folder. */
export type TerminalRequest = TerminalSpec | { readonly kind: "inherited" };

export interface LocalTerminalCreation {
	readonly api: DockviewApi;
	/** The Space the pane belongs to; the api's registration when omitted. It
	 * is fixed before any await because StrictMode may replace this Dockview
	 * while the Host creates the session. */
	readonly desktopId?: string;
	readonly cwd?: string;
	readonly position: PanelPosition | undefined;
	/** Reserved creation identity; a fresh one when omitted. */
	readonly sessionId?: string;
}

export interface LocalTerminalReceipt {
	readonly sessionId: string;
	readonly panelId: string;
	readonly binding: HmuxManagedPaneBindingV1 | HmuxStandalonePaneBindingV1;
}

function reserveTerminalSessionId(): string {
	return `term-${nanoid(8)}`;
}

/** One error that keeps every cause, first cause first. The last cause's pane
 * command code survives so a CLI receipt still says why nothing opened. */
function localTerminalFailure(causes: readonly unknown[]): Error {
	const detail = causes.map(errorMessage).join("; ");
	const last = causes[causes.length - 1];
	return last instanceof PaneCommandError
		? new PaneCommandError(last.code, detail)
		: new Error(detail);
}

/** Create a local shell pane: a managed Host when the backend offers one,
 * otherwise a standalone Host. The created identity and binding come back,
 * so a receipt never guesses the runtime. */
export async function createLocalTerminal(
	request: LocalTerminalCreation,
): Promise<LocalTerminalReceipt> {
	const { api, cwd, position } = request;
	const desktopId = request.desktopId ?? registeredDesktopIdFor(api);
	const sessionId = request.sessionId ?? reserveTerminalSessionId();
	const causes: unknown[] = [];
	try {
		if (await hmuxManagedShellReady()) {
			try {
				const created = await createHmuxManagedShellTerminalOn(
					api,
					cwd,
					position,
					undefined,
					desktopId,
					sessionId,
				);
				const { session } = created;
				return {
					sessionId: session.sessionId,
					panelId: created.panelId,
					binding: {
						...hmuxManagedBinding(session.sessionId, session.workspaceId),
						createIdempotencyKey: created.idempotencyKey,
						...(session.stopFence ? { stopFence: session.stopFence } : {}),
					},
				};
			} catch (error) {
				causes.push(error);
				console.warn(`[hmux managed shell] ${errorMessage(error)}`);
			}
		}
		if (!(await hmuxStandaloneReady())) {
			throw new PaneCommandError(
				"invalid_request",
				t("terminal.failure.unavailable"),
			);
		}
		const created = await createHmuxStandaloneTerminalOn(
			api,
			cwd,
			position,
			undefined,
			desktopId,
			{ operationId: sessionId },
		);
		return {
			sessionId: created.sessionId,
			panelId: created.panelId,
			binding: hmuxStandaloneBinding(created.sessionId, created.workspaceId),
		};
	} catch (error) {
		causes.push(error);
		throw localTerminalFailure(causes);
	}
}

function openLocalTerminal(
	api: DockviewApi,
	spec: LocalTerminalSpec,
	position: PanelPosition | undefined,
): Promise<void> {
	const sessionId = spec.sessionId ?? reserveTerminalSessionId();
	const target = position ?? rightRailPosition(api);
	return createStandaloneOnce(sessionId, () =>
		createLocalTerminal({
			api,
			cwd: spec.cwd,
			position: target,
			sessionId,
		}).catch((error: unknown) => {
			const detail = errorMessage(error);
			console.error(`[local terminal] ${detail}`);
			showErrorToast(t("terminal.failure.create", { detail }));
			// Reject the owned creation so a failure is not cached as a pane;
			// coalesced requests share this one notice.
			throw error;
		}),
	).then(
		() => undefined,
		() => undefined,
	);
}

/** No legacy fallback: a host without Hmux fails visibly (the
 * remoteHmuxTerminalSession header owns that policy). */
function openSshTerminal(
	api: DockviewApi,
	spec: SshTerminalSpec,
	position: PanelPosition | undefined,
): Promise<void> {
	const desktopId = registeredDesktopIdFor(api);
	if (!desktopId) {
		console.error(
			"[ssh terminal] dockview is not registered to a desktop — cannot prove remote pane ownership",
		);
		return Promise.resolve();
	}
	return openRemoteHmuxTerminalDetached({
		api,
		desktopId,
		hostId: spec.hostId,
		hostName: spec.hostName,
		cwd: spec.cwd,
		position,
		commandLine: spec.commandLine,
		title: spec.title,
	});
}

function inheritedTerminalSpec(
	focus: FocusContext | null,
	sshHosts: readonly SshHostConfig[],
): TerminalSpec {
	if (focus?.source === "ssh" && focus.hostId) {
		const host = sshHosts.find((candidate) => candidate.id === focus.hostId);
		if (host) {
			return {
				kind: "ssh",
				hostId: host.id,
				hostName: host.name,
				cwd: focus.cwd,
			};
		}
	}
	return {
		kind: "local",
		cwd: focus?.source === "local" ? focus.cwd : undefined,
	};
}

function resolveTerminalRequest(request: TerminalRequest): TerminalSpec {
	if (request.kind !== "inherited") return request;
	const { focusCtx, sshHosts } = useStore.getState();
	return inheritedTerminalSpec(focusCtx, sshHosts);
}

/** Open a new terminal pane on a mounted Dockview. Settles once the pane is
 * presented or its failure has been shown. */
export function openTerminal(
	api: DockviewApi,
	request: TerminalRequest,
	position?: PanelPosition,
): Promise<void> {
	const spec = resolveTerminalRequest(request);
	return spec.kind === "local"
		? openLocalTerminal(api, spec, position)
		: openSshTerminal(api, spec, position);
}

/** Open on a Space mounted in this window; an unmounted Space is left alone. */
export function openTerminalPanel(
	desktopId: string,
	request: TerminalRequest,
	position?: PanelPosition,
): Promise<void> {
	const api = getDockview(desktopId);
	return api ? openTerminal(api, request, position) : Promise.resolve();
}

/** Explicit read-only Hmux observer of a discovered session. A pane already
 * showing it is focused instead of duplicated. */
export function openHmuxTerminalPanel(
	desktopId: string,
	sessionId: string,
	workspaceId: string,
	cwd?: string,
	position?: PanelPosition,
): string | undefined {
	const api = getDockview(desktopId);
	if (!api) return undefined;
	const binding = hmuxLocalBinding(sessionId, workspaceId);
	const existing = findTerminalPanel(api, binding);
	if (existing) {
		existing.api.setActive();
		return existing.id;
	}
	return addPanePreservingSizes(api, {
		id: position?.replacement?.id ?? createPaneId(),
		component: "terminal",
		title: t("common.terminal"),
		params: { sessionId, cwd, binding },
		...placementOptions(position ?? autoSplitPosition(api)),
	}).id;
}

/** Spaces the user asked to start empty (DesktopBar '+'): the person picks
 * what to show. Every other new Space opens its first terminal by inheriting
 * the focus context. */
const desktopsStartingEmpty = new Set<string>();

export function markDesktopStartsEmpty(desktopId: string): void {
	desktopsStartingEmpty.add(desktopId);
	// Both StrictMode mounts must read the same mark, so it expires after the
	// mounts settle instead of being consumed by the first.
	setTimeout(() => desktopsStartingEmpty.delete(desktopId), 5000);
}

/** Remote creation plans a fresh session id per call, so a StrictMode double
 * mount would open two remote shells; a short-lived per-Space guard absorbs
 * the second mount. Local creation merges by its per-Space session id. */
const remoteInitialTerminalPending = new Set<string>();

export function openDesktopInitialTerminal(
	desktopId: string,
	api: DockviewApi,
): void {
	if (desktopsStartingEmpty.has(desktopId)) return;
	const spec = resolveTerminalRequest({ kind: "inherited" });
	if (spec.kind === "local") {
		void openTerminal(api, { ...spec, sessionId: `term-${desktopId}` });
		return;
	}
	if (remoteInitialTerminalPending.has(desktopId)) return;
	remoteInitialTerminalPending.add(desktopId);
	setTimeout(() => remoteInitialTerminalPending.delete(desktopId), 5000);
	void openTerminal(api, spec);
}
