import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { hmuxPaneHealthId } from "@/lib/terminal/terminalHealth";
import { showErrorToast } from "@/lib/toast";
import {
	getDockview,
	waitForDesktopDockview,
} from "@/lib/workspace/dock/dockRegistry";
import { createLocalTerminal } from "@/lib/workspace/dock/localTerminal";
import { waitForPaneQuickCommandTarget } from "@/lib/workspace/pane/paneQuickCommandTarget";
import { QuickCommandInputError } from "@/lib/workspace/pane/quickCommands";
import { useStore } from "@/store";

/** A line break would run the command, and a shell acts on other controls. */
const CONTROL = /\p{Cc}/u;

/** Commands whose terminal is still opening, so a second click adds none. */
const opening = new Set<string>();

/** Opens a local shell in the active Space with `command` typed and not run:
 *  the person reads it and presses Enter. Undefined where that can't be, in a
 *  window that shows no Space or for a command that is not one line of text. */
export function typedCommandTerminal(command: string): (() => void) | undefined {
	if (CONTROL.test(command) || !getDockview(useStore.getState().activeSpaceId)) {
		return undefined;
	}
	return () => {
		if (opening.has(command)) return;
		opening.add(command);
		const person = watchPerson();
		void open(command, person.hasActed)
			.catch((error: unknown) => {
				const detail =
					error instanceof QuickCommandInputError
						? t(error.message)
						: errorMessage(error);
				// The report that offered the command may be gone by now.
				showErrorToast(
					`${t("terminal.commandPane.openFailed", { detail })}\n${command}`,
				);
			})
			.finally(() => {
				person.stop();
				opening.delete(command);
			});
	};
}

const MODIFIERS: ReadonlySet<string> = new Set(["Shift", "Control", "Alt", "Meta"]);

/** Whether the person has gone on to something else since the click that is
 *  being handled. A modifier alone, and the second press of a double click, are
 *  not. A click made with a key counts until that key is up: held down, its
 *  repeats would go to the terminal and run the command. */
function watchPerson() {
	const click = window.event;
	let keyDown = click instanceof MouseEvent && click.detail === 0;
	let acted = false;
	const onKeyDown = (event: KeyboardEvent) => {
		if (!event.repeat && !MODIFIERS.has(event.key)) acted = true;
	};
	const onKeyUp = () => {
		keyDown = false;
	};
	const onMouseDown = (event: MouseEvent) => {
		if (event.detail < 2) acted = true;
	};
	window.addEventListener("keydown", onKeyDown, true);
	window.addEventListener("keyup", onKeyUp, true);
	window.addEventListener("mousedown", onMouseDown, true);
	return {
		hasActed: () => acted || keyDown,
		stop: () => {
			window.removeEventListener("keydown", onKeyDown, true);
			window.removeEventListener("keyup", onKeyUp, true);
			window.removeEventListener("mousedown", onMouseDown, true);
		},
	};
}

async function open(command: string, hasActed: () => boolean): Promise<void> {
	const { activeSpaceId: desktopId, setActiveSpace } = useStore.getState();
	// Another view, such as Work, may be in front of it.
	setActiveSpace(desktopId, "reveal");
	const api = await waitForDesktopDockview(desktopId);
	if (!api) throw new QuickCommandInputError("workspace.quickCommands.unavailable");
	const { panelId } = await createLocalTerminal({ api, desktopId, position: undefined });
	const closed = new AbortController();
	const removal = api.onDidRemovePanel((panel) => {
		if (panel.id === panelId) closed.abort();
	});
	const type = await waitForPaneQuickCommandTarget(
		hmuxPaneHealthId(desktopId, panelId),
		closed.signal,
	).finally(() => removal.dispose());
	// The person closed the new pane before it was ready.
	if (closed.signal.aborted) return;
	if (!type) throw new QuickCommandInputError("workspace.quickCommands.unavailable");
	// The keyboard goes to the command, also after a dialog that closed gave it
	// back to something else. But a person who has gone on to type elsewhere
	// keeps it: their Enter must not run the command.
	await type(
		{ id: "typed-command", label: "", text: command, appendEnter: false },
		{ keepFocus: hasActed() },
	);
}
