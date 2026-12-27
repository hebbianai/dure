// The hover of a pane header's health chip (#4657), open, for
// `pnpm ui:capture`. `?scene=` names the state, `stopped`, `error` or
// `recovering`, and what came with it: a `known` reason, one Dure has no words
// for (`unknown`), or `nothing`. `-ko` at its end reads it in Korean. The
// session is a fixture: nothing runs behind it.
import { createRoot } from "react-dom/client";
import { TooltipProvider } from "@/components/ui/tooltip";
import { PaneHealthBadge } from "@/components/workspace/PaneHealthBadge";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import type { PaneHealthChip } from "@/lib/workspace/pane/paneHealthChip";
import { paneHealthDetail } from "@/lib/workspace/pane/paneHealthDetail";
import "@/index.css";

const [state, came, korean] = (
	new URLSearchParams(location.search).get("scene") ?? "stopped-known"
).split("-");
const lang = korean === "ko" ? "ko" : "en";
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;

const CHIPS: Record<string, PaneHealthChip> = {
	stopped: "notResponding",
	error: "connectionError",
	recovering: "recovering",
};
const REASONS: Record<string, string> = {
	stopped: "structured_terminal_attach_initial_delivery_timeout",
	error: "hmux_structured_predecessor_retirement_timeout: prior WebView terminal surface is still retiring",
	recovering: "structured_terminal_reattach",
};
const chip = CHIPS[state];
const detail = paneHealthDetail({
	chip,
	...(came === "nothing"
		? { sessionLabel: "Hmux", metadata: undefined, health: undefined }
		: {
				sessionLabel: "web-dev",
				metadata: {
					sessionId: "standalone_4f1c09d2",
					sessionName: "web-dev",
					workspaceId: "sample",
					sessionClass: "managed",
					lifecycle: "ready",
					hostBuildVersion: "0.3.84+4b1f0c2d9e7a",
					terminalEpoch: "3",
					outputSeq: "18244",
					capabilities: [],
					health: "stale_transport",
					diagnostic: {
						code: "hmux_stale_transport",
						message: "the Host did not answer the last probe",
						retry: "refresh_session_census",
					},
					retirementPolicy: {
						kind: "after_graceful_last_client_departure_v1",
						gracePeriodMs: 5_000,
					},
				},
				health: {
					reason:
						came === "known"
							? REASONS[state]
							: "terminal_records_out_of_order: expected 18245, got 18301",
					terminalEpoch: "3",
					receivedSequence: 18_244,
					presentedSequence: 18_240,
				},
			}),
});

createRoot(document.getElementById("root")!).render(
	<TooltipProvider>
		<div className="h-screen bg-background text-foreground">
			<div className="@container/pane-chrome flex h-9 items-center gap-2 px-3 text-xs">
				<span className="min-w-0 flex-1 truncate">web-dev</span>
				<PaneHealthBadge chip={chip} detail={detail} />
			</div>
		</div>
	</TooltipProvider>,
);

const timer = setInterval(() => {
	if (document.querySelector("[data-slot='tooltip-content']")) {
		clearInterval(timer);
		return;
	}
	document
		.querySelector("[data-slot='tooltip-trigger']")
		?.dispatchEvent(new PointerEvent("pointermove", { bubbles: true, pointerType: "mouse" }));
}, 150);
