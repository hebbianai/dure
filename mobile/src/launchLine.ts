import type { TimelineRow } from "@/lib/team/timelineRows";
import { timeUntilIn } from "@/lib/ui/compactDuration";
import type { LogRow } from "./chatFrame";
import { element } from "./dom";
import type { Launch } from "./homeListing";
import { currentLanguage, t } from "./i18n";
import type { LaunchNotice, PlaceNotice } from "./newAgent";
import { cloudName, cloudStep } from "./newAgentCloud";
import { drawParts, partsAround, partsNaming, type TextPart } from "./textParts";

/** Which account a new agent got when the person picked none, and why;
 * `joined` to what the line says of its place. */
function launchLine({ reason, name = "", leftPercent: left, resetsAtMs }: LaunchNotice, nowMs: number, joined = false): TextPart[] {
	// Once the week has ended, its numbers say nothing any more.
	if (reason !== "first" || left === undefined || (past(resetsAtMs, nowMs)))
		return partsNaming(name, (standIn) => t("talk.account.chosen", { name: standIn }));
	if (resetsAtMs === undefined)
		return partsNaming(name, (standIn) => t(joined ? "talk.place.uses" : "talk.account.left", { name: standIn, left }));
	const time = timeUntilIn(currentLanguage(), resetsAtMs, nowMs);
	return partsNaming(name, (standIn) => t(joined ? "talk.place.usesWeek" : "talk.account.week", { name: standIn, left, time }));
}

const past = (resetsAtMs: number | undefined, nowMs: number) => resetsAtMs !== undefined && resetsAtMs <= nowMs;

function cloudLine({ account, leftPercent: left, resetsAtMs, setFor }: PlaceNotice, cloud: string, nowMs: number): TextPart[] {
	const said = (key: string, vars = {}) => partsNaming(account ?? "", (standIn) => t(`talk.place.${key}`, { cloud, name: standIn, ...vars }));
	const time = resetsAtMs === undefined ? "" : timeUntilIn(currentLanguage(), resetsAtMs, nowMs);
	const line = account === undefined
		? [{ text: t("talk.place.cloud", { cloud }) }]
		: left === undefined || past(resetsAtMs, nowMs)
			? said("cloudAccount")
			: said(time ? "cloudWeek" : "cloudLeft", { left, time });
	return setFor === undefined ? line : [...line, { text: " " }, ...partsAround("talk.place.setFor", "repository", setFor)];
}

/** Why the task stayed on the computer; undefined for a reason of a newer one. */
function whyHere({ why, account = "" }: PlaceNotice, cloud: string): string | undefined {
	const { files = 0, commits = 0, code, name = "" } = why ?? {};
	switch (why?.reason) {
		case "repository":
		case "unreadable":
		case "unmeasured":
		case "default_branch":
			return t(`talk.place.why.${why.reason}`);
		case "cloud_task_private":
			if (!why.line || !Number.isSafeInteger(why.line) || why.line < 1) return undefined;
			switch (why.kind) {
				case "home_path":
				case "email":
				case "login":
				case "private_host":
				case "key":
					return t(`talk.place.why.${why.kind}`, { line: why.line });
				default:
					return undefined;
			}
		case "unpublished":
			if (files && commits) return t("talk.place.why.filesAndCommits");
			if (files) return t(files === 1 ? "talk.place.why.file" : "talk.place.why.files", { files });
			return t(commits === 1 ? "talk.place.why.commit" : "talk.place.why.commits", { commits });
		case "branch":
			return t("talk.place.why.branch", { branch: name });
		case "account":
			return t("talk.place.why.account", { account, cloud });
		case "room":
		case "unused":
			return t(`talk.place.why.${why.reason}`, { cloud });
		case "setup":
			return [t("talk.place.why.setup", { cloud }), cloudStep(code)].filter(Boolean).join(" ");
	}
}

/** Everything Dure chose for a start, in one line. */
function startLine({ notice, place }: Launch, nowMs: number): TextPart[] {
	const account = notice && launchLine(notice, nowMs, !!place);
	if (!place) return account ?? [];
	const cloud = cloudName(place.providerId);
	if (place.notice.kind === "cloud") return cloudLine(place.notice, cloud, nowMs);
	const why = whyHere(place.notice, cloud);
	const here = partsNaming(place.computer, (computer) => t(why ? "talk.place.here" : "talk.place.hereOnly", { computer, why: why ?? "" }));
	return account ? [...here, { text: " " }, ...account] : here;
}

/** Dure's own words about the start, so not the person's: a line of their own under the message. */
export function launchRow(item: TimelineRow, launch: Launch | undefined, nowMs: number): LogRow | undefined {
	if (!launch || item.kind !== "message" || item.message.seq !== launch.seq || item.message.deletedAtMs !== undefined)
		return undefined;
	const parts = startLine(launch, nowMs);
	return {
		key: `launch:${JSON.stringify(parts)}`,
		draw: () => {
			const line = element("p", "talk__line");
			line.append(...drawParts(parts));
			return line;
		},
	};
}
