import { t } from "@/lib/i18n";
import { highlightExcerptSegments } from "@/lib/search/chatMessageSearch";
import type { NativeSearchMessageMeta } from "@/lib/search/nativeSearch";
import { momentLabel } from "@/lib/ui/moment";

/** Renders one retained Chat message match with highlighted passage, agent
 * name (and disambiguator when two agents share a name), project, computer,
 * and timestamp. */
export function ChatMessageSearchRow({
	meta,
	nowMs,
}: {
	meta: NativeSearchMessageMeta;
	nowMs: number;
}) {
	const segments = highlightExcerptSegments(meta.excerpt, meta.query);
	const formattedTime =
		meta.createdAtMs > 0 ? momentLabel(meta.createdAtMs, nowMs) : "";
	const isoTime =
		meta.createdAtMs > 0 ? new Date(meta.createdAtMs).toISOString() : undefined;
	return (
		<span className="flex min-w-0 flex-1 flex-col gap-0.5 py-1">
			<span className="line-clamp-1 text-sm text-foreground">
				{meta.role === "user" && (
					<span className="mr-1 font-medium text-muted-foreground">
						{t("search.message.youPrefix")}
					</span>
				)}
				{segments.map((segment, index) =>
					segment.matched ? (
						<mark
							key={index}
							className="rounded-xs bg-primary/20 px-0.5 text-foreground"
						>
							{segment.text}
						</mark>
					) : (
						<span key={index}>{segment.text}</span>
					),
				)}
			</span>
			<span className="flex min-w-0 items-center gap-1.5 text-[11px] text-muted-foreground">
				<span className="truncate font-medium text-foreground/80">
					{meta.agentName}
				</span>
				{meta.disambiguator && (
					<span
						data-slot="message-agent-disambiguator"
						className="shrink-0 rounded bg-muted/60 px-1 py-px text-[10px] text-muted-foreground"
					>
						{meta.disambiguator}
					</span>
				)}
				{meta.projectName && (
					<>
						<span aria-hidden="true">·</span>
						<span className="truncate">{meta.projectName}</span>
					</>
				)}
				{meta.computerName && (
					<>
						<span aria-hidden="true">·</span>
						<span className="truncate">{meta.computerName}</span>
					</>
				)}
				{formattedTime && (
					<>
						<span aria-hidden="true">·</span>
						<time
							dateTime={isoTime}
							title={isoTime}
							className="shrink-0 tabular-nums"
						>
							{formattedTime}
						</time>
					</>
				)}
			</span>
		</span>
	);
}
