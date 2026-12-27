import { ArrowRight } from "lucide-react";
import { useEffect, useId, useRef } from "react";
import { OnboardingImportCheckbox } from "@/components/onboarding/OnboardingImportCheckbox";
import { HostNameText } from "@/components/ssh/HostNameText";
import { Button } from "@/components/ui/button";
import { ScrollArea } from "@/components/ui/scroll-area";
import { t } from "@/lib/i18n";
import { splitAroundPlaceholder } from "@/lib/settings/mobilePairing";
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
				<ArrowRight data-icon="inline-end" />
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
	const names = hosts.map(({ name, host }) => name.trim() || host);
	const counts = new Map<string, number>();
	for (const name of names) counts.set(name, (counts.get(name) ?? 0) + 1);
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
					{hosts.map(({ id, host, user }, index) => {
						const name = names[index];
						const account = counts.get(name) === 1 ? undefined : `${user}@${host}`;
						return (
							<li key={id}>
								<label className="flex cursor-pointer items-start gap-2 py-1">
									<OnboardingImportCheckbox
										className="mt-0.5"
										label={account ? `${name} ${account}` : name}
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
		</section>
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
