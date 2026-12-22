/** Creation of a local shell pane, for `openTerminal`, the CLI and surfaces that
 *  write into the shell they opened. */

import type { DockviewApi } from "dockview-react";
import { nanoid } from "nanoid";
import {
	hmuxManagedShellReady,
	hmuxStandaloneReady,
} from "@/lib/hmux/standalone/hmuxStandaloneRollout";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import {
	createHmuxManagedShellSession,
	createHmuxManagedShellTerminalOn,
} from "@/lib/sessions/managed/managedShellTerminal";
import {
	type HmuxManagedPaneBindingV1,
	type HmuxStandalonePaneBindingV1,
	hmuxManagedBinding,
	hmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import { registeredDesktopIdFor } from "@/lib/workspace/dock/dockRegistry";
import {
	createHmuxStandaloneShellSession,
	createHmuxStandaloneTerminalOn,
} from "@/lib/workspace/dock/standaloneShellTerminal";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import type { PanelPosition } from "@/lib/workspace/pane/panePlacement";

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

export function reserveTerminalSessionId(): string {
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

export interface LocalShellSessionReceipt {
	readonly sessionId: string;
	readonly workspaceId: string;
	readonly cwd: string;
	readonly binding: HmuxManagedPaneBindingV1 | HmuxStandalonePaneBindingV1;
	readonly compensate: () => Promise<void>;
}

/** Create a local shell Host without coupling it to a Dockview Space pane:
 * managed-first when the backend offers one, otherwise standalone. */
export async function createLocalShellSession(request: {
	readonly cwd?: string;
	readonly sessionId?: string;
} = {}): Promise<LocalShellSessionReceipt> {
	const sessionId = request.sessionId ?? reserveTerminalSessionId();
	const causes: unknown[] = [];
	try {
		if (await hmuxManagedShellReady()) {
			try {
				const receipt = await createHmuxManagedShellSession({
					cwd: request.cwd,
					requestedSessionId: sessionId,
				});
				return {
					sessionId: receipt.created.session.sessionId,
					workspaceId: receipt.created.session.workspaceId,
					cwd: receipt.cwd,
					binding: receipt.binding,
					compensate: receipt.compensate,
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
		const receipt = await createHmuxStandaloneShellSession({
			cwd: request.cwd,
			operationId: sessionId,
		});
		return {
			sessionId: receipt.created.sessionId,
			workspaceId: receipt.created.workspaceId,
			cwd: receipt.cwd,
			binding: receipt.binding,
			compensate: receipt.abandon,
		};
	} catch (error) {
		causes.push(error);
		throw localTerminalFailure(causes);
	}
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
