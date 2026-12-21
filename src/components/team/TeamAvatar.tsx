import { UserRound } from "lucide-react";
import type { CSSProperties } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { useNameSettled } from "@/components/team/TeamName";
import { useAgentState } from "@/components/team/usePersonalAgents";
import { avatarTint } from "@/lib/team/principalLine";
import type { TeamPrincipal, UnnamedSender } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

/** A person's initial on their own soft tint, from the source graph's lane
 * hues mixed into the surface, so it reads the same in both themes. */
function tintStyle(id: string): CSSProperties {
	const lane = `var(--scm-lane-${avatarTint(id)})`;
	return {
		background: `color-mix(in oklch, ${lane} 22%, var(--background))`,
		color: `color-mix(in oklch, ${lane} 45%, var(--foreground))`,
	};
}

/** Who a row is about. 24 leads an author row; 16 sits in a list beside a
 * name. An agent is its provider glyph with its live state on the corner,
 * the mark every agent surface draws, unless `live` is false; a person is
 * their initial; someone whose name is on its way is blank, and one nobody
 * names (`useNameSettled`) is the plain mark of who `unnamed` says it is. */
export function TeamAvatar({
	principal,
	unnamed = "someone",
	size,
	live = true,
	className,
}: {
	principal: TeamPrincipal | undefined;
	unnamed?: UnnamedSender;
	size: 16 | 24;
	/** Its live state on the corner. A message says who wrote it, not how
	 * they are now: the list and the head show that. */
	live?: boolean;
	className?: string;
}) {
	const box = size === 24 ? "size-6" : "size-4";
	const state = useAgentState(principal);
	if (!principal) return <UnnamedAvatar unnamed={unnamed} size={size} className={className} />;
	if (principal.kind === "agent") {
		const glyph = (
			<AgentActivityGlyph
				agent
				provider={principal.provider}
				activity={live ? agentDisplayState(state) : undefined}
				size={14}
			/>
		);
		return size === 24 ? (
			<span
				className={cn(
					"flex shrink-0 items-center justify-center rounded-full bg-glass-tint-selected",
					box,
					className,
				)}
			>
				{glyph}
			</span>
		) : (
			<span className={cn("flex shrink-0 items-center justify-center", box, className)}>
				{glyph}
			</span>
		);
	}
	const initial = Array.from(principal.name.trim())[0];
	return (
		<span
			aria-hidden="true"
			style={tintStyle(principal.id)}
			className={cn(
				"flex shrink-0 items-center justify-center rounded-full leading-none font-medium uppercase",
				size === 24 ? "text-[11px]" : "text-[9px]",
				box,
				className,
			)}
		>
			{initial}
		</span>
	);
}

/** Blank while the name is on its way; then an agent's plain mark, or a
 * person's: a mark, never a letter that reads as an initial. */
function UnnamedAvatar({ unnamed, size, className }: { unnamed: UnnamedSender; size: 16 | 24; className?: string }) {
	const settled = useNameSettled(unnamed);
	return (
		<span
			aria-hidden="true"
			data-slot={settled ? "team-avatar-unnamed" : "team-avatar-unknown"}
			className={cn(
				"flex shrink-0 items-center justify-center rounded-full bg-glass-tint-selected text-muted-foreground",
				size === 24 ? "size-6" : "size-4",
				className,
			)}
		>
			{settled &&
				(unnamed === "agent" ? (
					<AgentActivityGlyph agent size={size === 24 ? 14 : 12} />
				) : (
					<UserRound className={size === 24 ? "size-3.5" : "size-3"} />
				))}
		</span>
	);
}
