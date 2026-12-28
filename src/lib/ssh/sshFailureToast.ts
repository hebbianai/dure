import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import {
	sshRefusalOf,
	sshRefusalStart,
	sshRefusalText,
} from "@/lib/ssh/sshHostRefusal";
import { sshRefusalSteps } from "@/lib/ssh/sshRefusalSteps";
import { showErrorToast } from "@/lib/toast";
import { typedCommandTerminal } from "@/lib/workspace/dock/typedCommandTerminal";

/** Reports a failure from a Host where no screen can hold it. `report` puts the
 *  caller's sentence around the detail, or leaves a refusal to speak for
 *  itself. A refused Host brings what fixes it: the command to open in a
 *  terminal where that is all there is to do, and otherwise how it starts, with
 *  the rest behind a button. */
export async function showSshFailureToast(
	error: unknown,
	report: (detail: string, refused: boolean) => string,
	options?: { paneId?: string; transient?: boolean },
): Promise<void> {
	const refusal = await sshRefusalOf(error);
	if (!refusal) {
		showErrorToast(report(errorMessage(error), false), options);
		return;
	}
	// Keep the steps and any command available to copy.
	const location = options?.paneId ? { paneId: options.paneId } : undefined;
	const [step, ...further] = refusal.steps;
	if (further.length) {
		const text = report(sshRefusalStart(refusal), true);
		// It comes back when a step opens a terminal: the next step waits here.
		const show = () => {
			showErrorToast(text, {
				...location,
				action: {
					label: t("ssh.refusal.showSteps"),
					run: () => sshRefusalSteps.publish({ refusal, onLeave: show }),
				},
			});
		};
		show();
		return;
	}
	const open = step?.command ? typedCommandTerminal(step.command) : undefined;
	showErrorToast(
		report(sshRefusalText(refusal, { opened: Boolean(open) }), true),
		open
			? { ...location, action: { label: t("ssh.refusal.openInTerminal"), run: open } }
			: location,
	);
}
