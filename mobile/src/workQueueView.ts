/**
 * The phone's Waiting in line band and waiting detail sheet (#4858):
 * - Collapsible band in Work (starts expanded, remembers folds in `workFolds.ts`).
 * - Groups by paired computer only when more than one computer has waiting starts.
 * - Full, never-truncated wait reason sentences; tapping a row opens its detail sheet.
 */

import iconChevronRight from "./assets/icon-chevron-right.svg";
import { element, glyph, groupHeading, sheetShell, withMessageLang } from "./dom";
import { t } from "./i18n";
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
	);
	const reason = element(
		"span",
		isPhoneQueueWarningReason(item.waitReason)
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
			t("work.queue.pendingUndo", {
				title: pending.title,
				computer: pending.computer,
			}),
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
 * when nothing waits and no failed Undo is pending. */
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

	const draw = (folded: boolean): void => {
		heading.setAttribute("aria-expanded", String(!folded));
		heading.replaceChildren(
			glyph(iconChevronRight, 12, "work-fold__chevron"),
			groupHeading(t("work.queue.bandTitle"), total),
		);
		content.hidden = folded;
	};
	draw(model.folded?.has(QUEUE_FOLD_KEY) === true);
	heading.addEventListener("click", () => {
		const folded = !content.hidden;
		draw(folded);
		actions.fold?.(QUEUE_FOLD_KEY, folded);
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

/** Bottom sheet showing one waiting start's reason, actions, setup facts, and
 * full task text. */
export function renderWorkQueueDetailSheet(
	model: WorkQueueDetailModel,
	actions: WorkQueueDetailActions,
): HTMLElement {
	const { entry, detail, loading, detailError, busy, now } = model;
	const item = detail ?? entry.item;
	const { host, panel } = sheetShell(
		item.title,
		() => {
			if (!busy) actions.dismiss();
		},
		"sheet--tray work-queue-sheet",
	);
	host.setAttribute("role", "dialog");
	host.setAttribute("aria-modal", "true");
	host.setAttribute("aria-label", item.title);

	const summary = element("div", "work-queue-sheet__summary");
	summary.append(
		element(
			"div",
			"work-queue-sheet__meta",
			t("work.queue.detail.positionAdded", {
				position: item.position,
				computer: entry.computer,
				added: formatPhoneQueueAddedTime(item.createdAtMs, now),
			}),
		),
	);

	const reasonText = formatPhoneQueueWaitReason(
		item.waitReason,
		entry.computer,
		now,
		item.providerId,
	);
	const reason = element(
		"p",
		isPhoneQueueWarningReason(item.waitReason)
			? "work-queue-sheet__reason work-queue-sheet__reason--warn"
			: "work-queue-sheet__reason",
		reasonText,
	);
	summary.append(reason);
	panel.append(summary);

	const canStart = canStartPhoneQueuedItemNow(item);
	const locked = Boolean(busy) || !entry.reachable;

	const controls = element("div", "work-queue-sheet__actions");
	const startNowBtn = element(
		"button",
		"pair-button pair-button--solid pair-button--block",
		t("work.queue.action.startNow"),
	);
	startNowBtn.type = "button";
	startNowBtn.dataset.queueAction = "startNow";
	startNowBtn.disabled = locked || !canStart;
	startNowBtn.addEventListener("click", () => actions.startNow(entry));
	controls.append(startNowBtn);

	if (item.position > 1) {
		const moveRow = element("div", "work-queue-sheet__move");
		const moveUpBtn = element(
			"button",
			"pair-button pair-button--outline work-queue-sheet__move-btn",
			t("work.queue.action.moveUp"),
		);
		moveUpBtn.type = "button";
		moveUpBtn.dataset.queueAction = "moveUp";
		moveUpBtn.disabled = locked;
		moveUpBtn.addEventListener("click", () => actions.moveUp(entry));
		moveRow.append(moveUpBtn);

		if (item.position > 2) {
			const moveFirstBtn = element(
				"button",
				"pair-button pair-button--outline work-queue-sheet__move-btn",
				t("work.queue.action.moveToFront"),
			);
			moveFirstBtn.type = "button";
			moveFirstBtn.dataset.queueAction = "moveToFront";
			moveFirstBtn.disabled = locked;
			moveFirstBtn.addEventListener("click", () => actions.moveToFront(entry));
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
	takeOutBtn.addEventListener("click", () => actions.takeOut(entry));
	controls.append(takeOutBtn);

	if (!entry.reachable) {
		const away = element(
			"p",
			"failed-start__away",
			t("talk.unreachable", { computer: entry.computer }),
		);
		controls.append(away);
	}
	panel.append(controls);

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
	if (facts.length > 0) {
		const list = element("dl", "session-info__facts work-queue-sheet__facts");
		for (const fact of facts) {
			const line = element("div", "session-info__fact");
			line.append(
				element("dt", "session-info__label", fact.label),
				element("dd", "session-info__value", fact.value),
			);
			list.append(line);
		}
		panel.append(list);
	}

	const taskText = detail ? detail.note : item.notePreview;
	if (taskText || loading || detailError) {
		const taskBlock = element("div", "work-queue-sheet__task");
		taskBlock.append(
			element("div", "session-info__label", t("work.queue.detail.task")),
		);
		if (taskText) {
			const note = element("div", "work-queue-sheet__note", taskText);
			withMessageLang(note, taskText);
			taskBlock.append(note);
		}
		if (loading) {
			taskBlock.append(
				element("p", "work-queue-sheet__hint", t("work.queue.detail.loading")),
			);
		} else if (detailError) {
			taskBlock.append(
				element("p", "work-queue-sheet__hint", detailError),
			);
		}
		panel.append(taskBlock);
	}

	const close = element(
		"button",
		"pair-button pair-button--ghost pair-button--block",
		t("common.close"),
	);
	close.type = "button";
	close.disabled = Boolean(busy);
	close.addEventListener("click", actions.dismiss);
	panel.append(close);

	return host;
}

/** Appends the open waiting-start detail sheet onto `view`, binding native Back. */
export function showQueueDetail(
	view: HTMLElement,
	queue: {
		openDetailModel(): OpenPhoneQueueDetail | undefined;
		closeDetail(): void;
		startNow(entry: PhoneQueuedEntry): Promise<boolean>;
		reorder(entry: PhoneQueuedEntry, move: "up" | "first"): Promise<boolean>;
		remove(entry: PhoneQueuedEntry): Promise<boolean>;
	} | undefined,
	back: (dismiss: () => void) => () => void,
): void {
	const openQueue = queue?.openDetailModel();
	if (!openQueue || !queue) return;
	view.append(
		renderWorkQueueDetailSheet(
			{ ...openQueue, now: Date.now() },
			{
				dismiss: back(() => queue.closeDetail()),
				startNow: (entry) => void queue.startNow(entry),
				moveUp: (entry) => void queue.reorder(entry, "up"),
				moveToFront: (entry) => void queue.reorder(entry, "first"),
				takeOut: (entry) => void queue.remove(entry),
			},
		),
	);
}
