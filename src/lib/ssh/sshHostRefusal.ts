import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	type SshHostRefusal,
	sshHostRefusal,
} from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import { hostToolsFailure } from "@/lib/ssh/hostToolsFailure";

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
	/** What to know beside the steps. */
	readonly notes?: readonly string[];
	/** The known_hosts name of an unknown key of the Host itself, not of a
	 *  jump host: Dure can ask the person about it on a card. */
	readonly askName?: string;
}

/** How the backend's text for a refused host key starts. A caller may have put
 *  its own context before it. */
const REFUSED =
	/remote_hmux_host_untrusted: |offered an SSH host key that is not trusted for it/;

/** Whether `error` reports a refused host key, or tools for the Host that
 *  could not be downloaded, for a screen to wait for the refusal instead of
 *  showing the backend's text first. */
export const isSshRefusal = (error: unknown) =>
	REFUSED.test(errorMessage(error)) || hostToolsFailure(error) !== undefined;

const shownKey = (text: string) => /\((SHA256:[^)]+)\)/.exec(text)?.[1];

/** Refusals the person has tried again after. */
const retried = new Set<string>();

/** Notes that the person tries again, so a refusal that comes back can say more. */
export function noteSshRetry(error: unknown): void {
	if (isSshRefusal(error)) retried.add(errorMessage(error));
}

/** The refusal that `error` reports, or null for any other failure.
 *
 *  The backend's text is English and has the command inside the sentence, for
 *  the CLI and the logs. It keeps the parts of each refusal it words, so the
 *  app asks for those instead of reading them out of the text. */
export async function sshRefusalOf(
	error: unknown,
): Promise<SshRefusalView | null> {
	const tools = hostToolsFailure(error);
	if (tools) return { message: tools.message, steps: [{ text: tools.step }] };
	if (!isSshRefusal(error)) return null;
	const text = errorMessage(error);
	try {
		if (!(await backendSupports(BACKEND_FEATURES.sshHostRefusal))) return null;
		const refusal = await sshHostRefusal(text);
		return refusal && sshRefusalView(refusal, retried.has(text) ? shownKey(text) : undefined);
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
	{ message, steps, notes = [] }: SshRefusalView,
	{ opened = false }: { opened?: boolean } = {},
) =>
	[
		message,
		...steps.flatMap(({ text, command, textToOpen }) =>
			opened ? [textToOpen ?? text] : command ? [text, command] : [text],
		),
		...notes,
	].join("\n");

/** What happened and the first thing to do, for a report with no room for all. */
export const sshRefusalStart = ({ message, steps }: SshRefusalView) =>
	[message, ...steps.slice(0, 1).map(({ text }) => text)].join("\n");

const accept = (command: string): SshRefusalStep => ({
	text: t("ssh.refusal.accept"),
	textToOpen: t("ssh.refusal.acceptInTerminal"),
	command,
});

const linesText = (lines: readonly number[]) =>
	t(lines.length === 1 ? "ssh.refusal.line" : "ssh.refusal.lines", {
		lines: lines.join(", "),
	});

/** `cameBack` is the fingerprint the server showed, for a refusal that a retry
 *  brought back. */
export function sshRefusalView(
	refusal: SshHostRefusal,
	cameBack?: string,
): SshRefusalView {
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
				...(refusal.reason === "unknown" && !refusal.jumpHost
					? { askName: refusal.name }
					: {}),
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
		case "shownRevoked":
			return {
				message: t("ssh.refusal.shownRevoked", { name }),
				steps: [{ text: t("ssh.refusal.askForNewKey") }],
			};
		case "unreadable":
			return {
				message: t("ssh.refusal.unreadable", { name }),
				steps: [{ text: refusal.detail }],
			};
		case "anotherType":
			return {
				message: refusal.shown
					? t("ssh.refusal.anotherType", {
							name,
							shown: refusal.shown,
							known: refusal.known.join(", "),
						})
					: t("ssh.refusal.anotherTypeUnread", {
							name,
							known: refusal.known.join(", "),
						}),
				steps: [
					{
						text: t("ssh.refusal.addOtherKeys"),
						textToOpen: t("ssh.refusal.addOtherKeysInTerminal"),
						command: refusal.connect,
					},
				],
				notes: [
					t("ssh.refusal.ifChanged"),
					...(cameBack
						? [t("ssh.refusal.underAnotherName", { name: refusal.name, key: cameBack })]
						: []),
				],
			};
		case "changed":
			return {
				message: t("ssh.refusal.changed", { name }),
				steps: [
					{ text: t("ssh.refusal.askWhetherChanged") },
					// A key the person accepted in Dure counts only while no file of
					// theirs holds one, so accepting the new key is enough there,
					// where ssh keeps it.
					...refusal.onFile
						.filter(({ keptBy }) => keptBy !== "dure")
						.map(({ file, lines, forget }) => {
							const place = { file, lines: linesText(lines) };
							return forget
								? { text: t("ssh.refusal.removeOld", place), command: forget }
								: { text: t("ssh.refusal.managedFile", place) };
						}),
					...(refusal.keepsKeys === false
						? [{ text: t("ssh.refusal.keepKeys") }]
						: []),
					{ text: t("ssh.refusal.acceptNew"), command: refusal.connect },
				],
			};
	}
}
