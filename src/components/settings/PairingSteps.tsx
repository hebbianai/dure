import { ArrowRight } from "lucide-react";
import { useEffect, useId, useRef } from "react";
import { OnboardingImportCheckbox } from "@/components/onboarding/OnboardingImportCheckbox";
import { HostNameText } from "@/components/ssh/HostNameText";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { t, tAround } from "@/lib/i18n";
import { pairingServerLabels, splitAroundPlaceholder } from "@/lib/settings/mobilePairing";
import { cn } from "@/lib/utils";
import type { SshHostConfig } from "@/types";

/** The parts of the steps that pair a phone, with this computer or with a
 *  server (#2247). */

/** Keep the counter and title in the same place throughout pairing. */
export function StepHeading({
	index,
	total,
	title,
	description,
	id,
	focusOnMount,
}: {
	index: number;
	total: number;
	title: string;
	description?: string;
	id?: string;
	focusOnMount?: boolean;
}) {
	const heading = useRef<HTMLHeadingElement>(null);
	useEffect(() => {
		if (focusOnMount) heading.current?.focus();
	}, [focusOnMount]);
	return (
		<div className="mb-4 flex shrink-0 flex-col gap-2.5">
			<span className="text-xs font-medium text-muted-foreground">
				{t("settings.mobile.step.counter", { index, total })}
			</span>
			<h3
				id={id}
				ref={heading}
				tabIndex={focusOnMount ? -1 : undefined}
				className="text-xl leading-[26px] font-semibold text-foreground outline-none"
			>
				{title}
			</h3>
			{description && <p className="text-sm text-muted-foreground">{description}</p>}
		</div>
	);
}

/** 번호가 붙은 한 단계. 원은 24px, 본문은 15/22 — 시안의 값 그대로. */
export function Step({ index, children }: { index: number; children: React.ReactNode }) {
	return (
		<li className="flex w-full items-start gap-3.5">
			<span className="grid size-6 shrink-0 place-items-center rounded-full border border-border text-[12.5px] font-semibold text-foreground shadow-xs">
				{index}
			</span>
			<div className="flex min-w-0 flex-1 flex-col gap-2.5 pt-0.5 text-[15px] leading-[22px] text-foreground">
				{children}
			</div>
		</li>
	);
}

export function StepActions({
	onContinue,
	label,
	note,
	busy,
	onBack,
}: {
	onContinue: () => void;
	label: string;
	note?: React.ReactNode;
	busy: boolean;
	onBack?: () => void;
}) {
	return (
		<div className={cn("mt-auto flex shrink-0 flex-wrap items-center justify-end gap-y-2", !onBack && "pt-8")}>
			{note}
			{onBack && (
				<Button variant="ghost" size="lg" className="mr-auto" onClick={onBack}>
					<ArrowRight data-icon="inline-start" className="rotate-180" />
					{t("common.back")}
				</Button>
			)}
			{busy && (
				<span role="status" className="px-3 text-sm">
					{t("settings.mobile.qr.building")}
				</span>
			)}
			<Button size="lg" className="h-10 px-8" disabled={busy} aria-busy={busy} onClick={onContinue}>
				{label}
				<ArrowRight aria-hidden="true" />
			</Button>
		</div>
	);
}

/** Saved SSH hosts, including those with a backend of their own. */
export function PairingServers({
	total,
	hosts,
	excluded,
	onChange,
}: {
	total: number;
	hosts: readonly SshHostConfig[];
	excluded: ReadonlySet<string>;
	onChange: (excluded: ReadonlySet<string>) => void;
}) {
	const title = useId();
	const allServers = t("settings.mobile.pair.allServers", { count: hosts.length });
	const selected = hosts.filter(({ id }) => !excluded.has(id)).length;
	const servers = pairingServerLabels(hosts);
	return (
		<section aria-labelledby={title} className="flex min-h-0 flex-1 flex-col text-sm">
			<StepHeading
				index={total - 1}
				total={total}
				title={t("settings.mobile.pair.servers")}
				description={t("settings.mobile.pair.serversDesc")}
				id={title}
				focusOnMount
			/>
			{hosts.length >= 5 && (
				<label className="mb-1 flex cursor-pointer items-center gap-2 py-1.5 font-medium">
					<OnboardingImportCheckbox
						label={allServers}
						checked={selected === hosts.length}
						indeterminate={selected > 0 && selected < hosts.length}
						onChange={(checked) => onChange(new Set(checked ? [] : hosts.map(({ id }) => id)))}
					/>
					{allServers}
				</label>
			)}
			<ScrollArea type="auto" className="-mx-1 min-h-0 flex-1" viewportClassName="overscroll-contain px-1">
				<ul className="pr-2">
					{servers.map(({ id, name, account, label }) => {
						return (
							<li key={id}>
								<label className="flex cursor-pointer items-start gap-2 py-1">
									<OnboardingImportCheckbox
										className="mt-0.5"
										label={label}
										checked={!excluded.has(id)}
										onChange={(checked) => {
											const next = new Set(excluded);
											if (checked) next.delete(id);
											else next.add(id);
											onChange(next);
										}}
									/>
									<span className="min-w-0">
										<HostNameText text={name} />
										{account && <> <HostNameText text={account} className="text-muted-foreground" /></>}
									</span>
								</label>
							</li>
						);
					})}
				</ul>
			</ScrollArea>
			{selected === 0 && (
				<p role="status" className="shrink-0 py-2 text-sm text-muted-foreground">
					{t("settings.mobile.pair.noneSelected")}
				</p>
			)}
		</section>
	);
}

export function ScanStep() {
	const [before, after] = tAround("settings.mobile.pair.step2", "button");
	return (
		<Step index={2}>
			<p>
				{before}
				<span className="inline-block rounded-md border border-border bg-muted px-2 text-xs font-medium">
					{t("settings.mobile.pair.scanButton")}
				</span>
				{after}
			</p>
		</Step>
	);
}

/** A quiet sentence with one action where it says `{link}`. */
export function SentenceWithLink({
	sentence,
	link,
	onClick,
}: {
	sentence: string;
	link: string;
	onClick: () => void;
}) {
	const { before, after } = splitAroundPlaceholder(sentence);
	return (
		<p className="text-xs text-muted-foreground">
			{before}
			<button
				type="button"
				onClick={onClick}
				className="font-medium text-muted-foreground underline underline-offset-4"
			>
				{link}
			</button>
			{after}
		</p>
	);
}
