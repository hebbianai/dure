// A start on a server that has no sign-in for its account. A sign-in that
// renews itself is never copied there without the person choosing it, so the
// start is refused and the agent's place asks (#4651). The refusal travels as
// `<code>: <sentence>`, because a pane, a receipt and the CLI keep it as text.
import { agentLoginAccount } from "@/lib/agents/agentAccountChoices";
import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import type { AccountProfile, Agent, Project, SshHostConfig } from "@/types";

const CODE = "account_server_sign_in_needed";
/** This computer has no sign-in for the account to copy either. */
const CODE_NOTHING_TO_COPY = "account_server_sign_in_only";
const WORDED = new RegExp(`\\b(${CODE}|${CODE_NOTHING_TO_COPY}): (.+)$`, "s");

export function serverSignInRefusalKey(code: string | undefined) {
	if (code === CODE) return "agents.serverSignIn.refused";
	if (code === CODE_NOTHING_TO_COPY) return "agents.serverSignIn.refusedNothingToCopy";
}

export class ServerSignInNeededError extends Error {
	readonly code: string;

	constructor(account: string, host: string, canCopy = true) {
		const code = canCopy ? CODE : CODE_NOTHING_TO_COPY;
		const sentence = canCopy
			? t("agents.serverSignIn.refused", { account, host })
			: t("agents.serverSignIn.refusedNothingToCopy", { account, host });
		super(`${code}: ${sentence}`);
		this.code = code;
		this.name = "ServerSignInNeededError";
	}
}

/** What a person reads of that refusal, from the error or its text; undefined
 * for any other failure. */
export function serverSignInNeeded(failure: unknown): string | undefined {
	return WORDED.exec(errorMessage(failure))?.[2];
}

/** Whether that refusal leaves copying this computer's sign-in as a choice. */
export function serverSignInCanCopy(failure: unknown): boolean {
	return WORDED.exec(errorMessage(failure))?.[1] === CODE;
}

/** Which account signs in on which server, and the folder its agent works in. */
export interface ServerSignInTarget {
	readonly host: SshHostConfig;
	readonly account: AccountProfile;
	readonly cwd: string;
}

export function serverSignInTarget(
	agent: Agent,
	project: Project | undefined,
	hosts: readonly SshHostConfig[],
	accounts: readonly AccountProfile[],
): ServerSignInTarget | undefined {
	const host = hosts.find(({ id }) => id === project?.sshHostId);
	const account = agentLoginAccount(agent, project, accounts);
	return host && account
		? { host, account, cwd: agent.worktreePath }
		: undefined;
}
