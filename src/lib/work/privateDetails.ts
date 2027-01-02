import { listOf, t } from "@/lib/i18n";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";

/** Why the cloud was not given a message: the kinds of private detail the
 * backend found in it, and nothing of what it found. Empty where its list
 * can't be read. */
export interface PrivateRefusal {
	readonly kinds: readonly string[];
}

const detailName = (kind: string) => t(`work.cloud.detail.${kind}`);

export function privateDetailOnLine(kind: string, line: number): string {
	return t("work.cloud.detailOnLine", { detail: detailName(kind), line });
}

/** The backend checked a message for a cloud agent before it kept it, and
 * refused it: nothing was sent or stored, and the same words sent again under
 * a new message ID go. */
export function privateRefusal(error: unknown): PrivateRefusal | undefined {
	if (!(error instanceof DureBackendRequestError) || error.code !== "cloud_task_private") return;
	return { kinds: [...new Set(error.findings?.map(({ kind }) => kind))] };
}

/** The kinds as the subject of the sentence. Korean marks it by whether the
 * last syllable ends in a consonant; no other language here does. */
function asSubject(details: string): string {
	const syllable = details.charCodeAt(details.length - 1) - 0xac00;
	const endsInConsonant = syllable >= 0 && syllable < 11_172 && syllable % 28 > 0;
	return t(
		endsInConsonant
			? "work.cloud.detailsSubject.afterConsonant"
			: "work.cloud.detailsSubject.afterVowel",
		{ details },
	);
}

export function privateRefusalMessage({ kinds }: PrivateRefusal): string {
	return kinds.length
		? t("work.cloud.messageDetails", { details: asSubject(listOf(kinds.map(detailName))) })
		: t("work.cloud.messagePrivate");
}
