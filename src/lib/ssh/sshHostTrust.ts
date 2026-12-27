import {
	BACKEND_FEATURES,
	backendSupports,
	type SshAskedKeyCheck,
	type SshGivenKeyCheck,
	type SshHostKeyQuestion,
	type SshKeyAskAnswer,
	type SshTrustedKeys,
	sshDureAcceptedKeys,
	sshHostKeyAnswer,
	sshHostKeyAsks,
	sshHostKeyCheck,
	sshHostKeyGiven,
	sshHostKeysForget,
	sshHostRegistered,
	sshHostTrustedKeys,
} from "@/lib/ipc";
import {
	type SshProfilePinRequest,
	sshProfilePin,
} from "@/lib/ipc/sshProfilePin";
import { onSshKeyTrustChanged } from "@/lib/ssh/dureAcceptedKeys";
import { sshConfigRoute } from "@/lib/ssh/sshConfigRegistration";
import { bringSshKeyCardForward } from "@/lib/ssh/sshKeyCardState";
import type { SshHostConfig } from "@/types";

/** A question about `host`'s key: where it is and how it is reached. Nothing
 *  logs in to answer it, so it carries nothing the Host logs in with. Its ID
 *  is written beside a key accepted for it, and names the card that asks the
 *  person about an unknown one. */
export function keyQuestion(host: SshHostConfig): SshHostKeyQuestion & { hostId: string } {
	return {
		host: host.host,
		port: host.port,
		user: host.user,
		auth: host.auth,
		...sshConfigRoute(host),
		hostId: host.id,
	};
}

/** Tells the app that the Host `hostId` is registered, newly or still after
 *  a removal that failed, so a key may be accepted for it again: an SSH
 *  config alias's Host gets the ID it had before it was removed. Best
 *  effort; where it doesn't land, the Host takes no key until the app
 *  restarts. */
export async function markSshHostRegistered(hostId: string): Promise<void> {
	try {
		if (await backendSupports(BACKEND_FEATURES.sshHostAcceptedKeys)) {
			await sshHostRegistered(hostId);
		}
	} catch (error) {
		console.error("[ssh host registered]", error);
	}
}

/** The person's answer on the card about `fingerprint`, the key `host`'s
 *  server showed: `accept` it, or decline it. */
export const answerSshHostKeyAsk = (
	host: SshHostConfig,
	fingerprint: string,
	accept: boolean,
): Promise<SshKeyAskAnswer> =>
	sshHostKeyAnswer(keyQuestion(host), fingerprint, accept);

/** Takes back the keys accepted in Dure for the Host `hostId`, before it is
 *  `removed` or dialled at another place. An app that keeps no such keys has
 *  none to take back. */
export async function takeBackSshHostKeys(
	hostId: string,
	{ removed }: { removed: boolean },
): Promise<number> {
	if (!(await backendSupports(BACKEND_FEATURES.sshHostAcceptedKeys))) return 0;
	return await sshHostKeysForget(hostId, removed);
}

/** `ask` about `host`, or undefined from an app backend that can't answer. */
async function askBackend<T>(
	ask: (question: SshHostKeyQuestion) => Promise<T>,
	host: SshHostConfig,
): Promise<T | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshHostTrust))) return undefined;
	return ask(keyQuestion(host));
}

/** The keys OpenSSH trusts for `host` where its connections look them up, or
 *  why there are none. */
export const sshHostTrustedKeysOf = (
	host: SshHostConfig,
): Promise<SshTrustedKeys | undefined> => askBackend(sshHostTrustedKeys, host);

/** Has the app pin the keys it trusts for `host` now as a backend profile's
 *  copy, where they are the ones `request` names (#2232). */
export const sshProfilePinOf = (
	host: SshHostConfig,
	request: SshProfilePinRequest,
) => sshProfilePin(keyQuestion(host), request);

/** The key `host`'s server shows now and whether it is trusted. An unknown
 *  key waits for the person on a card. With a `fingerprint` given on the
 *  command line, the key is trusted from now on where it matches as a first
 *  key for its name; an app that can't take one says so rather than checking
 *  without it. A check that fails is reported as unchecked, with why. */
export async function sshHostKeyCheckOf(
	host: SshHostConfig,
	fingerprint?: string,
): Promise<SshAskedKeyCheck | SshGivenKeyCheck | undefined> {
	try {
		if (fingerprint === undefined) {
			return await askBackend(sshHostKeyCheck, host);
		}
		if (!(await backendSupports(BACKEND_FEATURES.sshHostGivenKey))) {
			throw Object.assign(
				new Error("This Dure app can't take a host key fingerprint."),
				{ code: "ssh_host_fingerprint_unsupported" },
			);
		}
		return await sshHostKeyGiven(keyQuestion(host), fingerprint);
	} catch (error) {
		if (
			error &&
			typeof error === "object" &&
			"code" in error &&
			error.code === "ssh_host_fingerprint_unsupported"
		)
			throw error;
		const detail = error instanceof Error ? error.message : String(error);
		const unchecked = {
			state: "unchecked" as const,
			advice: "Dure could not check this Host's key.",
			detail,
		};
		return fingerprint === undefined
			? unchecked
			: {
					...unchecked,
					given: {
						fingerprint,
						outcome: "refused",
						advice: "Dure could not check this Host's key, so nothing was trusted.",
					},
				};
	}
}

/** Whether `host`'s server gives no answer now, asked for nothing but its key.
 *  False when it answers, when something else is in the way, and when this app
 *  can't tell. Asked without the Host's ID, so an unknown key raises no card. */
export async function sshHostUnreached(host: SshHostConfig): Promise<boolean> {
	try {
		const check = await askBackend(
			(question) => sshHostKeyCheck({ ...question, hostId: undefined }),
			host,
		);
		return check?.state === "unchecked" && check.unreached === true;
	} catch {
		return false;
	}
}

/** What checking a refused Host's key for a card came to: its card waits in
 *  front with the key's fingerprint, the key is trusted already, the person
 *  declined it, or something on file now says otherwise, or the key couldn't
 *  be read. */
export type SshKeyCardOffer =
	| { readonly state: "waiting"; readonly fingerprint: string }
	| { readonly state: "trusted" | "declined" | "otherwise" | "unread" };

/** Checks `host`'s key, which a connection refused as unknown, so that it
 *  waits for the person on the corner's card, and brings that card to the
 *  front. Nothing logs in to the Host. */
export async function askOnSshKeyCard(host: SshHostConfig): Promise<SshKeyCardOffer> {
	const check = await sshHostKeyCheckOf(host);
	if (check?.state === "known") return { state: "trusted" };
	if (check?.state !== "unknown")
		return { state: check?.state === "changed" ? "otherwise" : "unread" };
	if (check.ask?.state === "waiting" && check.fingerprint) {
		bringSshKeyCardForward({ hostId: host.id, fingerprint: check.fingerprint });
		return { state: "waiting", fingerprint: check.fingerprint };
	}
	return { state: check.ask?.state === "declined" ? "declined" : "otherwise" };
}

/** What the person did on the card that asks about `fingerprint`, the key
 *  the Host `hostId`'s server showed: `accepted` once Dure trusts that key
 *  for the Host, `declined` once no card asks about it any more and Dure
 *  still doesn't. It settles when Dure's key trust next changes so, and a
 *  read that fails waits for the next change; it fails when it can't hear
 *  those changes. */
export function sshKeyCardAnswered(
	hostId: string,
	fingerprint: string,
): Promise<"accepted" | "declined"> {
	return new Promise((resolve, reject) => {
		let stop: (() => void) | undefined;
		let answer: "accepted" | "declined" | undefined;
		let latest = 0;
		const settle = (answered: "accepted" | "declined") => {
			answer = answered;
			stop?.();
			resolve(answered);
		};
		const read = () => {
			const reading = ++latest;
			void Promise.all([sshDureAcceptedKeys(), sshHostKeyAsks()]).then(
				([accepted, asks]) => {
					if (answer || reading !== latest) return;
					if (
						accepted.some(
							(key) => key.hostId === hostId && key.fingerprint === fingerprint,
						)
					)
						settle("accepted");
					else if (
						!asks.some(
							(ask) => ask.state === "waiting" && ask.fingerprint === fingerprint,
						)
					)
						settle("declined");
				},
				(error) => console.warn("[ssh key card]", error),
			);
		};
		// Read once listening, so an answer given meanwhile is seen too. One
		// that can't listen would never hear the answer: it fails.
		void onSshKeyTrustChanged(read).then((unlisten) => {
			if (answer) unlisten();
			else {
				stop = unlisten;
				read();
			}
		}, reject);
	});
}
