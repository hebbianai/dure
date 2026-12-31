/**
 * The phone's Waiting in line band and waiting detail sheet (#4858):
 * - Collapsible band in Work (starts folded so agent requests stay on the first
 *   screen, remembers folds in `workFolds.ts`, and shows an amber dot when
 *   folded if any start waits for the person to act).
 * - Groups by paired computer only when more than one computer has waiting starts.
 * - Full, never-truncated wait reason sentences; tapping a row opens its detail sheet.
 * - Keeps an open detail sheet untouched while what it shows is unchanged, and
 *   preserves its scroll position when live updates change it.
 */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import { element, glyph, groupHeading, sheetShell, withMessageLang } from "./dom";
import { currentLanguage, t } from "./i18n";
import { providerGlyph } from "./providerGlyph";
import {
	canStartPhoneQueuedItemNow,
	formatPhoneQueueAddedTime,
	formatPhoneQueueWaitReason,
	groupPhoneQueuedEntries,
	isPhoneQueueWarningReason,
	phoneQueuePermissionLabel,
	phoneQueueProviderLabel,
	QUEUE_FOLD_KEY,
	type PendingPhoneQueueUndo,
	type PhoneQueuedEntry,
	type PhoneQueuedStartDetail,
} from "./workQueue";
import type { OpenPhoneQueueDetail, QueueBusyAction } from "./workQueueController";
import "./sessionInfoView.css";
import "./workQueueView.css";

export interface WorkQueueBandModel {
	readonly entries: readonly PhoneQueuedEntry[];
	readonly pendingUndos?: readonly PendingPhoneQueueUndo[];
	readonly now: number;
	readonly folded?: ReadonlySet<string>;
}

export interface WorkQueueBandActions {
	readonly open: (key: string) => void;
	readonly fold?: (key: string, folded: boolean) => void;
	readonly retryUndo?: (id: string) => void;
	readonly discardUndo?: (id: string) => void;
}

export interface WorkQueueDetailModel {
	readonly entry: PhoneQueuedEntry;
	readonly detail?: PhoneQueuedStartDetail;
	readonly loading?: boolean;
	readonly detailError?: string;
	readonly busy?: QueueBusyAction;
	readonly now: number;
}

export interface WorkQueueDetailActions {
	readonly dismiss: () => void;
	readonly startNow: (entry: PhoneQueuedEntry) => void;
	readonly moveUp: (entry: PhoneQueuedEntry) => void;
	readonly moveToFront: (entry: PhoneQueuedEntry) => void;
	readonly takeOut: (entry: PhoneQueuedEntry) => void;
}

interface QueueDetailSnapshot {
	readonly signature: string;
	readonly key: string;
	readonly title: string;
	readonly position: number;
	readonly metaText: string;
	readonly reasonText: string;
	readonly reasonWarn: boolean;
	readonly canStart: boolean;
	readonly reachable: boolean;
	readonly busy: QueueBusyAction | undefined;
	readonly awayText: string | undefined;
	readonly facts: readonly { readonly label: string; readonly value: string }[];
	readonly taskText: string;
	readonly loading: boolean;
	readonly detailError: string | undefined;
}

interface MountedQueueSheet {
	signature: string;
	key: string;
	entry: PhoneQueuedEntry;
	busy: QueueBusyAction | undefined;
	dismiss: () => void;
	actions: Omit<WorkQueueDetailActions, "dismiss">;
}

const mountedSheets = new WeakMap<HTMLElement, MountedQueueSheet>();

function itemNeedsAttention(
	item: Pick<PhoneQueuedEntry["item"], "unreadable" | "waitReason">,
): boolean {
	return item.unreadable || isPhoneQueueWarningReason(item.waitReason);
}

function renderQueueRow(
	entry: PhoneQueuedEntry,
	now: number,
	open: (key: string) => void,
): HTMLElement {
	const { item } = entry;
	const row = element("li", "work-row work-queue__row");
	row.dataset.queueKey = entry.key;

	const button = element("button", "work-row__open work-queue__open");
	button.type = "button";
	button.dataset.queueOpen = item.queueId;

	const lead = element("span", "session-row__lead work-row__lead");
	lead.append(providerGlyph(item.providerId ?? ""));

	const body = element("span", "work-row__body");
	const head = element("span", "work-row__head");
	head.append(
		element("span", "work-row__name", item.title),
		element("span", "work-row__time", `#${item.position}`),
	);
	body.append(head);

	const metaParts = [
		item.projectName,
		!entry.reachable ? t("talk.unreachable", { computer: entry.computer }) : undefined,
	].filter((part): part is string => Boolean(part));
	if (metaParts.length > 0) {
		body.append(element("span", "work-row__facts", metaParts.join(" · ")));
	}

	const reasonText = formatPhoneQueueWaitReason(
		item.waitReason,
		entry.computer,
		now,
		item.providerId,
		currentLanguage(),
		entry.isServer,
		"row",
	);
	const reason = element(
		"span",
		itemNeedsAttention(item)
			? "work-queue__reason work-queue__reason--warn"
			: "work-queue__reason",
		reasonText,
	);
	body.append(reason);

	button.append(lead, body);
	button.addEventListener("click", () => open(entry.key));
	row.append(button);
	return row;
}

function renderPendingUndoCard(
	pending: PendingPhoneQueueUndo,
	actions: WorkQueueBandActions,
): HTMLElement {
	const card = element("div", "work-queue__pending");
	card.setAttribute("role", "alert");
	card.dataset.pendingUndo = pending.id;
	card.append(
		element(
			"p",
			"work-queue__pending-title",
			t(
				pending.kind === "remove"
					? "work.queue.pendingRemove"
					: "work.queue.pendingUndo",
				{
					title: pending.title,
					computer: pending.computer,
				},
			),
		),
	);
	if (pending.error) {
		card.append(element("p", "work-queue__pending-error", pending.error));
	}
	const buttons = element("div", "work-queue__pending-actions");
	const retry = element(
		"button",
		"pair-button pair-button--outline work-queue__pending-btn",
		t("work.queue.retry"),
	);
	retry.type = "button";
	retry.dataset.undoRetry = pending.id;
	retry.addEventListener("click", () => actions.retryUndo?.(pending.id));

	const close = element(
		"button",
		"pair-button pair-button--ghost work-queue__pending-btn",
		t("common.close"),
	);
	close.type = "button";
	close.dataset.undoDiscard = pending.id;
	close.addEventListener("click", () => actions.discardUndo?.(pending.id));

	buttons.append(retry, close);
	card.append(buttons);
	return card;
}

/** Renders the collapsible Waiting in line band for Work, or an empty array
 * when nothing waits and no failed Undo is pending. Starts folded so agent
 * requests below stay on the first screen; carries an amber dot when folded if
 * any waiting start stands still until the person acts. */
export function renderWorkQueueBand(
	model: WorkQueueBandModel,
	actions: WorkQueueBandActions,
): HTMLElement[] {
	const pending = model.pendingUndos ?? [];
	const total = model.entries.length + pending.length;
	if (total === 0) return [];

	const heading = element("button", "work-fold work-queue__fold");
	heading.type = "button";
	heading.dataset.group = QUEUE_FOLD_KEY;

	const content = element("div", "work-queue");
	content.dataset.list = QUEUE_FOLD_KEY;

	for (const each of pending) {
		content.append(renderPendingUndoCard(each, actions));
	}
	for (const group of groupPhoneQueuedEntries(model.entries)) {
		if (group.heading) {
			content.append(element("div", "work-queue__place", group.heading));
		}
		const list = element("ul", "work-rows work-queue__rows");
		list.dataset.queueHub = group.hubId;
		list.append(
			...group.entries.map((entry) =>
				renderQueueRow(entry, model.now, actions.open),
			),
		);
		content.append(list);
	}

	const startsFolded = true;
	const needsAttention =
		pending.length > 0 ||
		model.entries.some(({ item }) => itemNeedsAttention(item));

	const draw = (folded: boolean): void => {
		heading.setAttribute("aria-expanded", String(!folded));
		const children: HTMLElement[] = [
			glyph(iconChevronRight, 12, "work-fold__chevron"),
			groupHeading(t("work.queue.bandTitle"), total),
		];
		if (folded && needsAttention) {
			const dot = element("span", "work-queue__attention-dot");
			dot.setAttribute("role", "img");
			dot.setAttribute("aria-label", t("work.queue.attention"));
			children.push(dot);
		}
		heading.replaceChildren(...children);
		content.hidden = folded;
	};
	// Keep departures from the default (starts folded), as Finished does.
	draw((model.folded?.has(QUEUE_FOLD_KEY) === true) !== startsFolded);
	heading.addEventListener("click", () => {
		const folded = !content.hidden;
		draw(folded);
		actions.fold?.(QUEUE_FOLD_KEY, folded !== startsFolded);
	});

	return [heading, content];
}

/** Renders matching queued starts inside Search results. */
export function renderWorkQueueSearchSection(
	entries: readonly PhoneQueuedEntry[],
	now: number,
	open: (key: string) => void,
): HTMLElement[] {
	if (entries.length === 0) return [];
	const heading = element("div", "work-heading");
	heading.append(groupHeading(t("work.queue.bandTitle"), entries.length));
	const list = element("ul", "work-rows work-queue__rows");
	list.dataset.list = "found-queue";
	list.append(...entries.map((entry) => renderQueueRow(entry, now, open)));
	return [heading, list];
}

function buildQueueDetailSnapshot(
	model: WorkQueueDetailModel,
): QueueDetailSnapshot {
	const { entry, detail, loading, detailError, busy, now } = model;
	const item = detail ?? entry.item;
	const metaText = t("work.queue.detail.positionAdded", {
		position: item.position,
		computer: entry.computer,
		added: formatPhoneQueueAddedTime(item.createdAtMs, now),
	});
	const reasonText = formatPhoneQueueWaitReason(
		item.waitReason,
		entry.computer,
		now,
		item.providerId,
		currentLanguage(),
		entry.isServer,
		"detail",
	);
	const reasonWarn = itemNeedsAttention(item);
	const canStart = canStartPhoneQueuedItemNow(item);
	const awayText = !entry.reachable
		? t("talk.unreachable", { computer: entry.computer })
		: undefined;

	const facts: Array<{ label: string; value: string }> = [];
	if (item.projectName) {
		facts.push({ label: t("new.project"), value: item.projectName });
	}
	const providerLabel = phoneQueueProviderLabel(item.providerId);
	if (providerLabel) {
		facts.push({ label: t("new.provider"), value: providerLabel });
	}
	if (item.accountName) {
		facts.push({ label: t("new.account"), value: item.accountName });
	}
	if (item.model) {
		const modelValue = item.effort
			? `${item.model} · ${item.effort}`
			: item.model;
		facts.push({ label: t("new.model"), value: modelValue });
	}
	const permissionLabel = phoneQueuePermissionLabel(item.permissionMode);
	if (permissionLabel) {
		facts.push({ label: t("new.permissions"), value: permissionLabel });
	}

	const taskText = detail ? detail.note : item.notePreview;
	const signature = JSON.stringify([
		currentLanguage(),
		entry.key,
		item.title,
		item.position,
		metaText,
		reasonText,
		reasonWarn,
		canStart,
		entry.reachable,
		busy ?? "",
		awayText ?? "",
		facts,
		taskText,
		Boolean(loading),
		detailError ?? "",
	]);

	return {
		signature,
		key: entry.key,
		title: item.title,
		position: item.position,
		metaText,
		reasonText,
		reasonWarn,
		canStart,
		reachable: entry.reachable,
		busy,
		awayText,
		facts,
		taskText,
		loading: Boolean(loading),
		detailError,
	};
}

function populateQueueDetailPanel(
	panel: HTMLElement,
	snapshot: QueueDetailSnapshot,
	currentEntry: () => PhoneQueuedEntry,
	actions: WorkQueueDetailActions,
): void {
	const nodes: HTMLElement[] = [
		element("div", "sheet__grip"),
		element("h2", "sheet__title", snapshot.title),
	];

	const summary = element("div", "work-queue-sheet__summary");
	summary.append(element("div", "work-queue-sheet__meta", snapshot.metaText));
	summary.append(
		element(
			"p",
			snapshot.reasonWarn
				? "work-queue-sheet__reason work-queue-sheet__reason--warn"
				: "work-queue-sheet__reason",
			snapshot.reasonText,
		),
	);
	nodes.push(summary);

	const locked = Boolean(snapshot.busy) || !snapshot.reachable;
	const controls = element("div", "work-queue-sheet__actions");
	const startNowBtn = element(
		"button",
		snapshot.canStart && snapshot.reachable
			? "pair-button pair-button--solid pair-button--block"
			: "pair-button pair-button--outline pair-button--block",
		t("work.queue.action.startNow"),
	);
	startNowBtn.type = "button";
	startNowBtn.dataset.queueAction = "startNow";
	startNowBtn.disabled = locked || !snapshot.canStart;
	startNowBtn.addEventListener("click", () => actions.startNow(currentEntry()));
	controls.append(startNowBtn);

	if (snapshot.position > 1) {
		const moveRow = element("div", "work-queue-sheet__move");
		const moveUpBtn = element(
			"button",
			"pair-button pair-button--outline work-queue-sheet__move-btn",
			t("work.queue.action.moveUp"),
		);
		moveUpBtn.type = "button";
		moveUpBtn.dataset.queueAction = "moveUp";
		moveUpBtn.disabled = locked;
		moveUpBtn.addEventListener("click", () => actions.moveUp(currentEntry()));
		moveRow.append(moveUpBtn);

		if (snapshot.position > 2) {
			const moveFirstBtn = element(
				"button",
				"pair-button pair-button--outline work-queue-sheet__move-btn",
				t("work.queue.action.moveToFront"),
			);
			moveFirstBtn.type = "button";
			moveFirstBtn.dataset.queueAction = "moveToFront";
			moveFirstBtn.disabled = locked;
			moveFirstBtn.addEventListener("click", () =>
				actions.moveToFront(currentEntry()),
			);
			moveRow.append(moveFirstBtn);
		}
		controls.append(moveRow);
	}

	const takeOutBtn = element(
		"button",
		"pair-button pair-button--outline pair-button--block work-queue-sheet__remove",
		t("work.queue.action.takeOut"),
	);
	takeOutBtn.type = "button";
	takeOutBtn.dataset.queueAction = "takeOut";
	takeOutBtn.disabled = locked;
	takeOutBtn.addEventListener("click", () => actions.takeOut(currentEntry()));
	controls.append(takeOutBtn);

	if (snapshot.awayText) {
		controls.append(element("p", "failed-start__away", snapshot.awayText));
	}
	nodes.push(controls);

	if (snapshot.facts.length > 0) {
		const list = element("dl", "session-info__facts work-queue-sheet__facts");
		for (const fact of snapshot.facts) {
			const line = element("div", "session-info__fact");
			line.append(
				element("dt", "session-info__label", fact.label),
				element("dd", "session-info__value", fact.value),
			);
			list.append(line);
		}
		nodes.push(list);
	}

	if (snapshot.taskText || snapshot.loading || snapshot.detailError) {
		const taskBlock = element("div", "work-queue-sheet__task");
		taskBlock.append(
			element("div", "session-info__label", t("work.queue.detail.task")),
		);
		if (snapshot.taskText) {
			const note = element("div", "work-queue-sheet__note", snapshot.taskText);
			withMessageLang(note, snapshot.taskText);
			taskBlock.append(note);
		}
		if (snapshot.loading) {
			taskBlock.append(
				element("p", "work-queue-sheet__hint", t("work.queue.detail.loading")),
			);
		} else if (snapshot.detailError) {
			taskBlock.append(
				element("p", "work-queue-sheet__hint", snapshot.detailError),
			);
		}
		nodes.push(taskBlock);
	}

	const close = element(
		"button",
		"pair-button pair-button--ghost pair-button--block",
		t("common.close"),
	);
	close.type = "button";
	close.disabled = Boolean(snapshot.busy);
	close.addEventListener("click", actions.dismiss);
	nodes.push(close);

	panel.replaceChildren(...nodes);
}

/** Bottom sheet showing one waiting start's reason, actions, setup facts, and
 * full task text. */
export function renderWorkQueueDetailSheet(
	model: WorkQueueDetailModel,
	actions: WorkQueueDetailActions,
): HTMLElement {
	const snapshot = buildQueueDetailSnapshot(model);
	const { host, panel } = sheetShell(
		snapshot.title,
		() => {
			if (!snapshot.busy) actions.dismiss();
		},
		"sheet--tray work-queue-sheet",
	);
	host.setAttribute("role", "dialog");
	host.setAttribute("aria-modal", "true");
	host.setAttribute("aria-label", snapshot.title);
	populateQueueDetailPanel(panel, snapshot, () => model.entry, actions);
	return host;
}

/** Keeps the open waiting-start detail sheet in sync on `view` and binds native
 * Back. Leaves the mounted sheet untouched when nothing shown changed, and
 * preserves its panel scroll position across live updates of the same item. */
export function showQueueDetail(
	view: HTMLElement,
	queue:
		| {
				openDetailModel(): OpenPhoneQueueDetail | undefined;
				closeDetail(): void;
				startNow(entry: PhoneQueuedEntry): Promise<boolean>;
				reorder(entry: PhoneQueuedEntry, move: "up" | "first"): Promise<boolean>;
				remove(entry: PhoneQueuedEntry): Promise<boolean>;
		  }
		| undefined,
	back: (dismiss: () => void) => () => void,
	now = Date.now(),
): void {
	const existing = view.querySelector<HTMLElement>(":scope > .work-queue-sheet");
	const openQueue = queue?.openDetailModel();
	if (!openQueue || !queue) {
		existing?.remove();
		return;
	}

	const dismiss = back(() => queue.closeDetail());
	const liveActions: Omit<WorkQueueDetailActions, "dismiss"> = {
		startNow: (entry) => void queue.startNow(entry),
		moveUp: (entry) => void queue.reorder(entry, "up"),
		moveToFront: (entry) => void queue.reorder(entry, "first"),
		takeOut: (entry) => void queue.remove(entry),
	};
	const snapshot = buildQueueDetailSnapshot({ ...openQueue, now });

	const mounted = existing ? mountedSheets.get(existing) : undefined;
	if (existing && mounted) {
		mounted.entry = openQueue.entry;
		mounted.busy = openQueue.busy;
		mounted.dismiss = dismiss;
		mounted.actions = liveActions;
		if (mounted.signature === snapshot.signature) {
			return;
		}
		const panel = existing.querySelector<HTMLElement>(".sheet__panel");
		const sameItem = mounted.key === snapshot.key;
		const previousScrollTop = sameItem && panel ? panel.scrollTop : 0;
		mounted.signature = snapshot.signature;
		mounted.key = snapshot.key;
		existing.setAttribute("aria-label", snapshot.title);
		if (panel) {
			populateQueueDetailPanel(panel, snapshot, () => mounted.entry, {
				dismiss: () => mounted.dismiss(),
				startNow: (entry) => mounted.actions.startNow(entry),
				moveUp: (entry) => mounted.actions.moveUp(entry),
				moveToFront: (entry) => mounted.actions.moveToFront(entry),
				takeOut: (entry) => mounted.actions.takeOut(entry),
			});
			panel.scrollTop = previousScrollTop;
		}
		return;
	}

	existing?.remove();
	const state: MountedQueueSheet = {
		signature: snapshot.signature,
		key: snapshot.key,
		entry: openQueue.entry,
		busy: openQueue.busy,
		dismiss,
		actions: liveActions,
	};
	const { host, panel } = sheetShell(
		snapshot.title,
		() => {
			if (!state.busy) state.dismiss();
		},
		"sheet--tray work-queue-sheet",
	);
	host.setAttribute("role", "dialog");
	host.setAttribute("aria-modal", "true");
	host.setAttribute("aria-label", snapshot.title);
	populateQueueDetailPanel(panel, snapshot, () => state.entry, {
		dismiss: () => state.dismiss(),
		startNow: (entry) => state.actions.startNow(entry),
		moveUp: (entry) => state.actions.moveUp(entry),
		moveToFront: (entry) => state.actions.moveToFront(entry),
		takeOut: (entry) => state.actions.takeOut(entry),
	});
	mountedSheets.set(host, state);
	view.append(host);
}
