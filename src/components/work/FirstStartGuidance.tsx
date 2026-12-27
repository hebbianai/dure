import {
	type Dispatch,
	type RefObject,
	type SetStateAction,
	useEffect,
	useId,
	useRef,
	useState,
} from "react";
import { useAgentRegistryHydrated } from "@/components/agents/useAgentIndex";
import { useDocumentVisible } from "@/components/common/useDocumentVisible";
import { Button } from "@/components/ui/button";
import { FirstStartHintScene } from "@/components/work/FirstStartHintScene";
import { useFirstStartFacts } from "@/components/work/useFirstStartFacts";
import { useWorkConversations } from "@/components/work/useWorkConversations";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { t } from "@/lib/i18n";
import {
	completedFirstStartHints,
	firstStartOffer,
	type FirstStartOffer,
} from "@/lib/onboarding/firstStartHints";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { windowSidebarScope } from "@/lib/sidebar/windowSidebarState";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import {
	retireFirstStartHistory as retire,
	useFirstStartHistory,
} from "./useFirstStartHistory";

const MIN_SIDEBAR_WIDTH = 224;
const MIN_COMPACT_HEIGHT = 440;
const MIN_SCENE_HEIGHT = 640;

const COPY = {
	new: {
		title: "onboarding.firstSteps.new.title",
		body: "onboarding.firstSteps.new.body",
		action: "onboarding.firstSteps.new.action",
	},
	reply: {
		title: "onboarding.firstSteps.reply.title",
		body: "onboarding.firstSteps.reply.body",
		action: "onboarding.firstSteps.reply.action",
	},
	phone: {
		title: "onboarding.firstSteps.phone.title",
		body: "onboarding.firstSteps.phone.body",
		action: "onboarding.firstSteps.phone.action",
	},
} as const;

/** The shared sidebar slot also works from Spaces; New never advertises itself. */
export function FirstStartGuidance({
	container,
	blocked,
}: {
	container: RefObject<HTMLDivElement | null>;
	blocked: boolean;
}) {
	const hydrated = useAgentRegistryHydrated();
	const { seen } = useFirstStartHistory(hydrated);
	const [active, setActive] = useState<FirstStartOffer>();
	if (
		!hydrated ||
		windowSidebarScope() !== "main" ||
		(seen.length === 3 && !active)
	)
		return null;
	return (
		<FirstStartSession
			container={container}
			blocked={blocked}
			active={active}
			setActive={setActive}
		/>
	);
}

function FirstStartSession({
	container,
	blocked,
	active,
	setActive,
}: {
	container: RefObject<HTMLDivElement | null>;
	blocked: boolean;
	active: FirstStartOffer | undefined;
	setActive: Dispatch<SetStateAction<FirstStartOffer | undefined>>;
}) {
	const { seen, startedBefore } = useFirstStartHistory();
	const started = useWorkNewStore((state) => state.started);
	const newOpen = useWorkNewStore((state) => state.open);
	const tab = useWindowSidebarStore((state) => state.tab);
	const list = useWorkConversations();
	const columns = useWorkConversationStore((state) => state.columns);
	const visible = useDocumentVisible();
	const [focused, setFocused] = useState(() => document.hasFocus());
	const [layout, setLayout] = useState({ fits: false, showScene: false });
	const facts = useFirstStartFacts(list.direct, {
		started: started !== null || startedBefore,
		hasAgents: startedBefore,
		visible: visible && focused && !blocked,
	});
	const title = useId();
	const body = useId();
	const card = useRef<HTMLElement>(null);
	useEffect(() => {
		const focus = () => setFocused(document.hasFocus());
		window.addEventListener("focus", focus);
		window.addEventListener("blur", focus);
		return () => {
			window.removeEventListener("focus", focus);
			window.removeEventListener("blur", focus);
		};
	}, []);
	useEffect(() => {
		const element = container.current;
		if (!element) return;
		const measure = () => {
			const fitsWidth = element.clientWidth >= MIN_SIDEBAR_WIDTH;
			setLayout({
				fits: fitsWidth && element.clientHeight >= MIN_COMPACT_HEIGHT,
				showScene: fitsWidth && element.clientHeight >= MIN_SCENE_HEIGHT,
			});
		};
		measure();
		const observer = new ResizeObserver(measure);
		observer.observe(element);
		return () => observer.disconnect();
	}, [container]);
	const view = {
		newOpen: tab === "work" && (newOpen || (!list.selected && !list.waiting)),
		conversations:
			tab === "work" && !newOpen
				? [
						...(list.selected?.direct ? [list.selected.direct.key] : []),
						...list.every.flatMap((row) =>
							row.direct && columns.includes(row.key) ? [row.direct.key] : [],
						),
					]
				: [],
	};
	const completed = completedFirstStartHints(facts);
	useEffect(() => {
		retire(completed);
	}, [completed]);
	const candidate = firstStartOffer(facts, seen, view);
	const same =
		active &&
		candidate?.id === active.id &&
		(active.id !== "reply" ||
			(candidate.id === "reply" && active.row.key === candidate.row.key));
	useEffect(() => {
		if (active && !same) {
			setActive(undefined);
			return;
		}
		if (!active && candidate && layout.fits && visible && focused && !blocked) {
			setActive(candidate);
		}
	}, [active, candidate, same, layout.fits, visible, focused, blocked, setActive]);
	useEffect(() => {
		if (!active || blocked || !layout.fits) return;
		const dismissOnEscape = (event: KeyboardEvent) => {
			if (
				event.key === "Escape" &&
				!event.defaultPrevented &&
				!event.isComposing &&
				(document.activeElement === document.body ||
					card.current?.contains(document.activeElement))
			) {
				retire([active.id]);
				setActive(undefined);
			}
		};
		window.addEventListener("keydown", dismissOnEscape);
		return () => window.removeEventListener("keydown", dismissOnEscape);
	}, [active, blocked, layout.fits, setActive]);
	if (!active || !same || !layout.fits || blocked || !visible) return null;
	const copy = COPY[active.id];
	const values = active.id === "phone" ? { page: t("settings.nav.phone") } : undefined;
	const dismiss = () => {
		retire([active.id]);
		setActive(undefined);
	};
	const act = () => {
		if (active.id === "new") requestQuickDispatch();
		else if (active.id === "phone") openSettingsPage("mobile");
		else {
			const workspace = directConversations().workspaceOf(
				active.row.source.profile,
			);
			if (!workspace) return;
			void openWorkConversation(
				{
					organization: workspace.organization,
					conversation: active.row.conversation,
				},
				{ focusComposer: true },
			);
		}
		retire([active.id]);
		setActive(undefined);
	};
	return (
		<section
			ref={card}
			data-slot="first-start-hint"
			data-step={active.id}
			aria-labelledby={title}
			aria-describedby={body}
			className="mx-2 mb-3 mt-4 max-w-80 shrink-0 overflow-hidden rounded-xl border border-border bg-card text-card-foreground shadow-sm"
		>
			{layout.showScene && (
				<FirstStartHintScene step={active.id} paused={!focused} />
			)}
			<div className="p-3.5">
				<h2
					id={title}
					className="m-0 mb-2 text-[15px] leading-[21px] font-semibold"
				>
					{t(copy.title)}
				</h2>
				<p
					id={body}
					className="m-0 text-xs leading-[19px] text-muted-foreground"
				>
					{t(copy.body, values)}
				</p>
				<div className="mt-4 flex flex-wrap items-center justify-between gap-2">
					<Button
						variant="ghost"
						size="sm"
						className="px-0 text-muted-foreground"
						onClick={dismiss}
					>
						{t("onboarding.firstSteps.notNow")}
					</Button>
					<Button
						size="sm"
						className="ml-auto h-auto min-h-8 max-w-full whitespace-normal text-left"
						onClick={act}
					>
						{t(copy.action, values)}
					</Button>
				</div>
			</div>
		</section>
	);
}
