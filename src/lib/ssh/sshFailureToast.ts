import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { sshRefusalOf, sshRefusalText } from "@/lib/ssh/sshHostRefusal";
import { showErrorToast, type ToastOptions } from "@/lib/toast";
import { typedCommandTerminal } from "@/lib/workspace/dock/typedCommandTerminal";

/** Reports a failure from a Host where no screen can hold it. `report` puts the
 *  caller's sentence around the detail, or leaves a refusal to speak for
 *  itself. A refused Host brings the command that fixes it: to open in a
 *  terminal where it is all there is to do, else in the text. */
export async function showSshFailureToast(
	error: unknown,
	report: (detail: string, refused: boolean) => string,
	options?: ToastOptions,
): Promise<void> {
	const refusal = await sshRefusalOf(error);
	const [step, ...further] = refusal?.steps ?? [];
	const open =
		step?.command && !further.length ? typedCommandTerminal(step.command) : undefined;
	showErrorToast(
		report(
			refusal
				? sshRefusalText(refusal, { opened: Boolean(open) })
				: errorMessage(error),
			refusal !== null,
		),
		open
			? { ...options, action: { label: t("ssh.refusal.openInTerminal"), run: open } }
			: options,
	);
}
