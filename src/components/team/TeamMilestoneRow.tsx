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
import { TeamName } from "@/components/team/TeamName";
import { t } from "@/lib/i18n";
import {
	type MilestoneGlyph,
	type MilestoneTone,
	presentMilestone,
} from "@/lib/team/milestoneKinds";
import { clockTime } from "@/lib/ui/moment";
import { principalName, type TeamMilestone } from "@/lib/team/teamModel";
import { ExternalTextLink } from "@/components/common/ExternalTextLink";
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
				{/* Room for the time stays, whatever the words. */}
				<span className="max-w-[calc(100%-4.5rem)] shrink-0 wrap-anywhere">
					<span className="font-medium text-foreground/80">
						<TeamName name={principalName(snapshot.directory, milestone.agent)} unnamed="agent" />
					</span>{" "}
					<span className={shown.tone === "quiet" ? undefined : TONES[shown.tone]}>
						{t(shown.labelKey)}
					</span>
					{shown.failureKey && <> · {t(shown.failureKey)}</>}
				</span>
				{shown.url && (
					<ExternalTextLink href={shown.url} className="min-w-0 shrink no-underline">
						<span className="truncate">{shown.url.replace(/^https:\/\/[^/]+\//, "")}</span>
					</ExternalTextLink>
				)}
				<time className="shrink-0 tabular-nums">{clockTime(milestone.atMs)}</time>
			</span>
		</div>
	);
}
