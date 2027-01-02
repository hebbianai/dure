import { History } from "lucide-react";
import { useMemo } from "react";
import { Button } from "@/components/ui/button";
import { WorkAppRequestColumn } from "@/components/work/WorkAppRequests";
import { WorkBackendLoopBanner } from "@/components/work/WorkBackendLoopBanner";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { WorkConversationColumns } from "@/components/work/WorkConversationColumns";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { WorkRecoveryRiskBanner } from "@/components/work/WorkRecoveryRiskBanner";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { WorkWaitingQueueDetail } from "@/components/work/WorkWaitingQueueDetail";
import { useWorkSignIn, WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { WindowContentPainted } from "@/components/workspace/WindowContentPainted";
import { t } from "@/lib/i18n";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	selectedQueuedWorkEntry,
	useWorkStartQueueStore,
} from "@/lib/work/workStartQueueStore";

/** The Work view in the main area (#2651), in front of the Spaces deck
 * (which stays mounted behind it): the conversation of the row the list
 * shows, and those opened beside it, or the New composer when opened. */
export function WorkMain() {
	const { selected, waiting } = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
	const queueByProfile = useWorkStartQueueStore((state) => state.byProfile);
	const selectedQueueKey = useWorkStartQueueStore((state) => state.selectedKey);
	const selectedQueueEntry = useMemo(
		() =>
			selectedQueuedWorkEntry({
				byProfile: queueByProfile,
				selectedKey: selectedQueueKey,
			}),
		[queueByProfile, selectedQueueKey],
	);
	const queueShown = !newOpen && selectedQueueEntry !== null;
	const appsOpen = useWorkConversationStore((state) => state.appRequests.length > 0);
	const newShown = newOpen || (!appsOpen && !queueShown && !selected && !waiting);
	// What New opens beside it, such as a CLI's installer, goes on while the
	// person looks at a conversation.
	const setup = useWorkSignIn(() => {});
	return (
		<div
			data-slot="work-main"
			className="pane-card-surface absolute inset-0 flex flex-col overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
		>
			<WorkBackendLoopBanner />
			<WorkRecoveryRiskBanner />
			<div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
				{newShown ? (
					<section className="flex min-h-0 min-w-0 flex-1 flex-col">
						<header className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-glass-hairline px-4">
							<h1 className="m-0 text-xs font-medium">{t("work.new.title")}</h1>
							<Button
								type="button"
								variant="ghost"
								size="xs"
								className="h-7 gap-1.5 px-2 text-xs text-muted-foreground hover:text-foreground"
								onClick={() => useWorkImportSessionStore.getState().openDialog()}
							>
								<History aria-hidden="true" className="size-3.5" />
								{t("work.importSession.action")}
							</Button>
						</header>
						<WorkSignInPlace.Provider value={setup.open}>
							<WorkNewComposer
								onCancel={() => useWorkNewStore.getState().close()}
							/>
						</WorkSignInPlace.Provider>
					</section>
				) : queueShown ? (
					<WorkWaitingQueueDetail entry={selectedQueueEntry} />
				) : appsOpen ? (
					<WorkAppRequestColumn />
				) : (
					<WorkConversationColumns />
				)}
				<WorkSignInPanel signIn={setup} behind={!newShown} />
			</div>
			{/* While Work is in front, it is what this window exists to show. */}
			<WindowContentPainted />
		</div>
	);
}
