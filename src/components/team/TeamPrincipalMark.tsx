import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { agentDisplayState } from "@/lib/team/teamNotices";
import { cn } from "@/lib/utils";

/** Who a row is about, in the 14px slot the sidebar's glyphs use: an
 * agent's provider glyph with its live state on the corner, the same mark
 * every agent surface draws; a person's initial in a quiet ring. */
export function TeamPrincipalMark({
	principal,
	className,
}: {
	principal: TeamPrincipal | undefined;
	className?: string;
}) {
	if (principal?.kind === "agent") {
		return (
			<AgentActivityGlyph
				provider={principal.provider}
				activity={agentDisplayState(principal.state)}
				size={14}
				className={className}
			/>
		);
	}
	const initial = Array.from(principal?.name.trim() ?? "")[0] ?? "?";
	return (
		<span
			aria-hidden="true"
			className={cn(
				"flex size-3.5 shrink-0 items-center justify-center rounded-full bg-glass-tint-selected text-[8px] leading-none font-medium text-muted-foreground uppercase",
				className,
			)}
		>
			{initial}
		</span>
	);
}
