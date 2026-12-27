/** The track and fill shared by the account meter and Chat. */
export function UsageRing({
	pct,
	level,
	arcClassName = "transition-[stroke-dashoffset,stroke]",
	trackClassName = "stroke-muted-foreground/30",
}: {
	pct: number | null;
	level: "normal" | "warning" | "danger" | "unknown";
	arcClassName?: string;
	trackClassName?: string;
}) {
	const ringColor =
		level === "danger"
			? "var(--status-error)"
			: level === "warning"
				? "var(--status-warn)"
				: "var(--muted-foreground)";
	return (
		<svg
			viewBox="0 0 24 24"
			className="absolute inset-0 size-full -rotate-90"
			aria-hidden="true"
		>
			<circle
				data-slot="usage-meter-ring-track"
				cx="12"
				cy="12"
				r="10"
				fill="none"
				strokeWidth="2"
				strokeDasharray={pct == null ? "2 3" : undefined}
				className={trackClassName}
			/>
			{pct != null && pct > 0 && (
				<circle
					data-slot="usage-meter-ring-value"
					cx="12"
					cy="12"
					r="10"
					pathLength="100"
					fill="none"
					stroke={ringColor}
					strokeWidth="2"
					strokeLinecap="round"
					strokeDasharray="100"
					strokeDashoffset={100 - pct}
					className={arcClassName}
				/>
			)}
		</svg>
	);
}
