import { isHmuxProviderSessionSourceBinding } from "@/lib/hmux/identity/hmuxProviderSessionSource";
import {
	type HmuxPaneBindingV1,
	normalizeTerminalPaneBindingV1,
} from "@/lib/terminal/terminalBinding";

/** A local shell pane's parameters with the folder its shell is in now, so a
 * shell that replaces it opens there. `launchCwd` keeps the folder the pane
 * opened its shell in, for when the other one is gone. Undefined when nothing
 * changes, and when the pane no longer shows the Session that reported the
 * folder. */
export function projectShellPaneWorkingDirectory(
	current: Record<string, unknown>,
	attachedBinding: HmuxPaneBindingV1,
	cwd: string,
): Record<string, unknown> | undefined {
	const shown = normalizeTerminalPaneBindingV1(current.binding);
	if (
		!isHmuxProviderSessionSourceBinding(attachedBinding, "terminal") ||
		shown?.source !== attachedBinding.source ||
		shown.runtime !== attachedBinding.runtime ||
		shown.workspaceId !== attachedBinding.workspaceId ||
		shown.sessionId !== attachedBinding.sessionId ||
		shown.sessionId !== current.sessionId ||
		current.cwd === cwd
	) {
		return undefined;
	}
	return { ...current, cwd, launchCwd: current.launchCwd ?? current.cwd };
}
