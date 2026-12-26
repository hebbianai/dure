import { WorkConversationColumns } from "@/components/work/WorkConversationColumns";
import { WorkNewComposer } from "@/components/work/WorkNewComposer";
import { WorkRecoveryRiskBanner } from "@/components/work/WorkRecoveryRiskBanner";
import { WorkSignInPanel } from "@/components/work/WorkSignInPanel";
import { useWorkSignIn, WorkSignInPlace } from "@/components/work/useWorkSignIn";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { WindowContentPainted } from "@/components/workspace/WindowContentPainted";
import { t } from "@/lib/i18n";
import { useWorkNewStore } from "@/lib/work/workNewStore";

/** The Work view in the main area (#2651), in front of the Spaces deck
 * (which stays mounted behind it): the conversation of the row the list
 * shows, and those opened beside it, or the New composer when opened. */
export function WorkMain() {
	const { selected, waiting } = useWorkConversations();
	const newOpen = useWorkNewStore((state) => state.open);
	const newShown = newOpen || (!selected && !waiting);
	// What New opens beside it, such as a CLI's installer, goes on while the
	// person looks at a conversation.
	const setup = useWorkSignIn(() => {});
	return (
		<div
			data-slot="work-main"
			className="pane-card-surface absolute inset-0 flex flex-col overflow-hidden rounded-[var(--glass-radius-pane)] bg-glass-pane"
		>
			<WorkRecoveryRiskBanner />
			<div className="flex min-h-0 min-w-0 flex-1 overflow-hidden">
				{newShown ? (
					<section className="flex min-h-0 min-w-0 flex-1 flex-col">
						<header className="flex h-10 shrink-0 items-center border-b border-glass-hairline px-4">
							<h1 className="m-0 text-xs font-medium">{t("work.new.title")}</h1>
						</header>
						<WorkSignInPlace.Provider value={setup.open}>
							<WorkNewComposer
								onCancel={() => useWorkNewStore.getState().close()}
							/>
						</WorkSignInPlace.Provider>
					</section>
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
