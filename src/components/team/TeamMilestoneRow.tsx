import {
	CircleCheck,
	CircleDot,
	CircleStop,
	CircleX,
	GitMerge,
	GitPullRequest,
	MessageCircleQuestion,
	ShieldAlert,
} from "lucide-react";
import type { ComponentType } from "react";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { t } from "@/lib/i18n";
import {
	type MilestoneGlyph,
	type MilestoneTone,
	presentMilestone,
} from "@/lib/team/milestoneKinds";
import { clockTime } from "@/lib/team/teamTime";
import { principalName, type TeamMilestone } from "@/lib/team/teamModel";
import { openExternalUrl } from "@/lib/platform/externalOpen";
import { cn } from "@/lib/utils";

const GLYPHS: Readonly<Record<MilestoneGlyph, ComponentType<{ className?: string }>>> = {
	started: CircleDot,
	finished: CircleCheck,
	input: MessageCircleQuestion,
	approval: ShieldAlert,
	failed: CircleX,
	stopped: CircleStop,
	pull_request: GitPullRequest,
	merged: GitMerge,
};

const TONES: Readonly<Record<MilestoneTone, string>> = {
	quiet: "text-muted-foreground",
	attention: "text-status-warn",
	danger: "text-destructive",
};

/** What an agent did, as one compact event row under the messages, never a
 * chat bubble (design 10): its mark, the agent, the kind's words, the one
 * field members may see, and the time. A kind this build does not know is
 * left out. */
export function TeamMilestoneRow({ milestone }: { milestone: TeamMilestone }) {
	const { snapshot } = useTeamChannels();
	const shown = presentMilestone(milestone);
	if (!shown) return null;
	const Glyph = GLYPHS[shown.glyph];
	return (
		<div
			data-slot="team-milestone"
			className="grid grid-cols-[1.5rem_minmax(0,1fr)] items-center gap-x-2.5 py-1 text-meta text-muted-foreground"
		>
			<Glyph aria-hidden="true" className={cn("size-3.5 justify-self-center", TONES[shown.tone])} />
			<span className="flex min-w-0 items-center gap-1.5">
				<span className="shrink-0">
					<span className="font-medium text-foreground/80">
						{principalName(snapshot.directory, milestone.agent)}
					</span>{" "}
					<span className={shown.tone === "quiet" ? undefined : TONES[shown.tone]}>
						{t(shown.labelKey)}
					</span>
					{shown.failureKey && <> · {t(shown.failureKey)}</>}
				</span>
				{shown.url && (
					<a
						href={shown.url}
						title={shown.url}
						className="min-w-0 truncate text-link hover:underline"
						onClick={(event) => {
							event.preventDefault();
							void openExternalUrl(shown.url ?? "");
						}}
					>
						{shown.url.replace(/^https:\/\/[^/]+\//, "")}
					</a>
				)}
				<time className="shrink-0 tabular-nums">{clockTime(milestone.atMs)}</time>
			</span>
		</div>
	);
}
