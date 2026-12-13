import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	type SshHostRefusal,
	sshHostRefusal,
} from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";

/** One thing to do about a refused Host, with the command that does it. */
interface SshRefusalStep {
	readonly text: string;
	readonly command?: string;
	/** Instead of `text`, where a button opens the command and it isn't shown. */
	readonly textToOpen?: string;
}

/** Why Dure did not log in to a Host, as a screen shows it. */
export interface SshRefusalView {
	readonly message: string;
	readonly steps: readonly SshRefusalStep[];
}

/** How the backend's text for a refused host key starts. A caller may have put
 *  its own context before it. */
const REFUSED = /remote_hmux_host_untrusted: /;

/** Whether `error` reports a refused host key, for a screen to wait for the
 *  refusal instead of showing the backend's text first. */
export const isSshRefusal = (error: unknown) =>
	REFUSED.test(errorMessage(error));

/** The refusal that `error` reports, or null for any other failure.
 *
 *  The backend's text is English and has the command inside the sentence, for
 *  the CLI and the logs. It keeps the parts of each refusal it words, so the
 *  app asks for those instead of reading them out of the text. */
export async function sshRefusalOf(
	error: unknown,
): Promise<SshRefusalView | null> {
	if (!isSshRefusal(error)) return null;
	const text = errorMessage(error);
	try {
		if (!(await backendSupports(BACKEND_FEATURES.sshHostRefusal))) return null;
		const refusal = await sshHostRefusal(text);
		return refusal && sshRefusalView(refusal);
	} catch (failure) {
		// The caller still has the backend's own sentence to show.
		console.warn("[ssh host refusal]", failure);
		return null;
	}
}

/** A failure as plain text, for a toast or a dialog that cannot hold rows: the
 *  translated refusal with each command on its own line, or the error's words. */
export async function sshFailureText(error: unknown): Promise<string> {
	const view = await sshRefusalOf(error);
	return view ? sshRefusalText(view) : errorMessage(error);
}

/** The refusal as plain text. With `opened`, a button beside it opens the
 *  command in a terminal, so the text says that and leaves the command out. */
export const sshRefusalText = (
	{ message, steps }: SshRefusalView,
	{ opened = false }: { opened?: boolean } = {},
) =>
	[
		message,
		...steps.flatMap(({ text, command, textToOpen }) =>
			opened ? [textToOpen ?? text] : command ? [text, command] : [text],
		),
	].join("\n");

const accept = (command: string): SshRefusalStep => ({
	text: t("ssh.refusal.accept"),
	textToOpen: t("ssh.refusal.acceptInTerminal"),
	command,
});

export function sshRefusalView(refusal: SshHostRefusal): SshRefusalView {
	const name = refusal.jumpHost
		? t("ssh.refusal.jumpHost", { name: refusal.name })
		: t("ssh.refusal.host", { name: refusal.name });
	switch (refusal.reason) {
		case "unknown":
		case "certificateAuthority":
		case "knownHostsCommand":
			return {
				message: t(`ssh.refusal.${refusal.reason}`, { name }),
				steps: [accept(refusal.connect)],
			};
		case "notKept":
			return {
				message: t("ssh.refusal.notKept", { name }),
				steps: [
					{ text: t("ssh.refusal.keepKeys") },
					accept(refusal.connect),
				],
			};
		case "revoked":
			return {
				message: t("ssh.refusal.revoked", { name }),
				steps: [{ text: t("ssh.refusal.askForNewKey") }],
			};
		case "unreadable":
			return {
				message: t("ssh.refusal.unreadable", { name }),
				steps: [{ text: refusal.detail }],
			};
	}
}
