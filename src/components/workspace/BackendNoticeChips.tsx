import { Titled } from "@/components/ui/tooltip";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	type BackendNotice,
	backendNotices,
} from "@/lib/platform/backendNotices";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { cn } from "@/lib/utils";

/** 타이틀바의 백엔드 정합 칩 — 정상(current)일 땐 아무것도 그리지 않는다.
 *  skew를 조용히 겪으면 pane 이동·attach가 원인 불명으로 깨져 보인다는 것이
 *  2026-07-28 사건의 교훈: 상태를 보이게 하고 처방(재시작)을 tooltip에 싣는다.
 *  A replaced or an outdated SSH backend gets its own chip, which opens
 *  Settings → Backends (#1751, #1932). So does an older backend in the way of
 *  this computer's own (#1995). */
export function BackendNoticeChips() {
	const compatibility = useBackendCompatibilityStore((s) => s.compatibility);
	const backends = useBackendCompatibilityStore((s) => s.backends);
	const previous = usePreviousBackendStore((s) => s.shown);
	return backendNotices(compatibility, backends, previous).map((notice) => (
		<BackendNoticeChip key={notice.id} notice={notice} />
	));
}

const TONE_CLASS: Record<
	BackendNotice["tone"],
	{ readonly chip: string; readonly hover: string }
> = {
	warning: {
		chip: "border-status-warn/40 bg-status-warn/10 text-status-warn",
		hover: "hover:bg-status-warn/15",
	},
	critical: {
		chip: "border-destructive/40 bg-destructive/10 text-destructive",
		hover: "hover:bg-destructive/15",
	},
};

function BackendNoticeChip({ notice }: { notice: BackendNotice }) {
	const { action } = notice;
	const description = [...notice.detail, action?.hint]
		.filter(Boolean)
		.join(" ");
	const tone = TONE_CLASS[notice.tone];
	const className = cn(
		"rounded border px-1.5 py-0.5 text-[10px] leading-none font-medium",
		tone.chip,
	);
	const title = (
		<span className="grid gap-0.5">
			{notice.detail.map((line) => (
				<span key={line}>{line}</span>
			))}
			{action && (
				<span className="mt-1 text-primary-foreground/70">{action.hint}</span>
			)}
		</span>
	);
	return (
		<Titled title={title}>
			{action ? (
				<button
					type="button"
					data-nodrag
					data-backend-notice={notice.id}
					className={cn(
						className,
						tone.hover,
						"outline-none transition-colors focus-visible:ring-1 focus-visible:ring-ring",
					)}
					aria-label={description}
					onClick={() => openSettingsPage(action.settingsPage)}
				>
					{notice.label}
				</button>
			) : (
				<span
					data-nodrag
					data-backend-notice={notice.id}
					className={className}
					aria-label={description}
				>
					{notice.label}
				</span>
			)}
		</Titled>
	);
}
