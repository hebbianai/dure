import { Clock } from "lucide-react";
import { type RefObject, useEffect } from "react";
import { create } from "zustand";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { t } from "@/lib/i18n";
import { markOnboardingDismissed } from "@/lib/onboarding/onboardingEntry";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { showToast } from "@/lib/toast";
import { cn } from "@/lib/utils";
import {
	NEW_AGENT_DRAFT,
	launchIntent,
	type NewAgentChoices,
	type StartNewAgentRequest,
} from "@/lib/work/newAgentDraft";
import {
	queueNewAgent,
	type QueuedNewAgentResult,
} from "@/lib/work/queueNewAgent";
import { watchWorkStartQueueProfile } from "@/lib/work/workStartQueueRuntime";
import {
	isQueueSupportedOnProfile,
	useWorkStartQueueStore,
} from "@/lib/work/workStartQueueStore";
import type { useWorkNew } from "./useWorkNew";
import { workNewLaunchErrorText } from "./workNewLaunchError";

export interface WorkNewQueueProps {
	readonly queue?: (
		request: StartNewAgentRequest,
	) => Promise<QueuedNewAgentResult>;
	readonly queueSupported?: boolean;
	readonly onQueued?: (result: QueuedNewAgentResult) => void;
}

export interface UseWorkNewQueueActionContext extends WorkNewQueueProps {
	readonly hostName: string | null;
	readonly hide: boolean;
	readonly disabled: boolean;
	readonly hasDraftContent: boolean;
	readonly sending: boolean;
	readonly pickingFolderRef: RefObject<boolean>;
	readonly mountedRef: RefObject<boolean>;
	readonly inputRef: RefObject<HTMLTextAreaElement | null>;
	readonly onFailure: (
		cause: unknown,
		failedFor: Pick<NewAgentChoices, "provider" | "hostId"> | undefined,
		message: string | undefined,
	) => void;
}

// The window has one New draft. Its queue request outlives the composer
// when the person opens a conversation and comes back to New.
const useQueueing = create<boolean>(() => false);

export function useWorkNewQueueAction(
	state: ReturnType<typeof useWorkNew>,
	context: UseWorkNewQueueActionContext,
) {
	const {
		hostName,
		hide,
		disabled,
		hasDraftContent,
		sending,
		pickingFolderRef,
		mountedRef,
		inputRef,
		queue = queueNewAgent,
		queueSupported: queueSupportedOverride,
		onQueued,
		onFailure,
	} = context;
	const queueing = useQueueing();
	const queueByProfile = useWorkStartQueueStore((store) => store.byProfile);

	useEffect(() => {
		if (!state.profile) return;
		return watchWorkStartQueueProfile(state.profile);
	}, [state.profile]);

	const queueSupported =
		queueSupportedOverride ??
		isQueueSupportedOnProfile(queueByProfile, state.profile);
	const show = queueSupported && (!state.choices.workLevel || state.auto?.queuedLevels === true) && !hide && !state.backendSetup && !state.attempt;
	// Queuing stays enabled when the login is at its usage limit (#4858).
	const cannotQueue =
		!show || disabled || state.offline || Boolean(state.checkingBackend);

	const submit = async () => {
		const current = draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT);
		if (
			cannotQueue ||
			current.sending ||
			useQueueing.getState() ||
			pickingFolderRef.current ||
			!hasDraftContent
		) {
			return;
		}
		onFailure(undefined, undefined, undefined);
		const normalizedChoices = {
			...state.choices,
			...(state.isRepo ? {} : { checkouts: undefined }),
		};
		const fingerprint = JSON.stringify({
			choices: launchIntent(normalizedChoices),
			body: current.body,
			files: current.files,
		});
		const store = useWorkStartQueueStore.getState();
		const requestId =
			store.pendingDraftQueueKey?.fingerprint === fingerprint
				? store.pendingDraftQueueKey.requestId
				: crypto.randomUUID();
		store.setPendingDraftQueueKey({ fingerprint, requestId });
		const request: StartNewAgentRequest = {
			...normalizedChoices,
			requestId,
			body: current.body,
			files: current.files,
		};
		useQueueing.setState(true);
		try {
			const result = await queue(request);
			useWorkStartQueueStore.getState().setPendingDraftQueueKey(null);
			markOnboardingDismissed();
			useComposerDrafts.getState().change(NEW_AGENT_DRAFT, (latest) =>
				latest.body === request.body && latest.files === request.files
					? { body: "", files: [], sending: false }
					: { sending: false },
			);
			if (request.workLevel) state.change({ autoProvider: true, workLevel: undefined, workLevelRoute: undefined, effort: null });
			if (request.name && state.choices.name === request.name) {
				state.change({ name: null });
			}
			if (result.outcome.kind === "queued") {
				showToast(
					t("work.queue.toast.queued", {
						position: result.outcome.item.position,
						title: result.outcome.item.title,
					}),
				);
			} else {
				showToast(t("work.queue.toast.alreadyStarted"));
			}
			onQueued?.(result);
			if (mountedRef.current) inputRef.current?.focus();
		} catch (cause) {
			onFailure(cause, request, workNewLaunchErrorText(cause, hostName));
		} finally {
			useQueueing.setState(false);
		}
	};

	const button = show ? (
		<Button
			type="button"
			variant={state.limited ? "secondary" : "ghost"}
			size="xs"
			data-slot="work-new-queue-action"
			disabled={cannotQueue || sending || queueing || !hasDraftContent}
			aria-busy={queueing || undefined}
			className={cn(
				"h-7 gap-1.5 rounded-full px-2.5 text-xs font-medium",
				!state.limited &&
					"text-muted-foreground hover:bg-glass-tint-hover hover:text-foreground",
			)}
			onClick={() => void submit()}
		>
			{queueing ? (
				<DureLoader decorative />
			) : (
				<Clock aria-hidden="true" className="size-3.5" />
			)}
			{t("work.new.startWhenRoom")}
		</Button>
	) : undefined;

	return {
		queueing,
		isQueueing: useQueueing.getState,
		button,
	};
}
