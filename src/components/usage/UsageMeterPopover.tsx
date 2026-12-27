import { Popover } from "radix-ui";
import { type ReactNode, type Ref, useId } from "react";
import { ProviderGlyph } from "@/components/agents/ProviderLogo";
import { HoverFacts } from "@/components/ui/hover-facts";
import { UsageRing } from "@/components/ui/usage-ring";
import { Titled } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import { MENU_GLASS_FILL_CLASS, MENU_SIDE_OFFSET } from "@/lib/ui/menuSurface";
import { keepPointerOpenFocusOnSurface } from "@/lib/ui/pointerOpenFocus";
import type { UsageHover } from "@/lib/usage/usageHover";
import { compactUsageIndicator, type GroupRoom } from "@/lib/usage/usageMeter";
import { cn } from "@/lib/utils";
import { PROVIDERS, type Provider } from "@/types";

function UsageMeter({
	provider,
	pct,
	room,
}: {
	provider: Provider;
	pct: number | null;
	room?: GroupRoom;
}) {
	const indicator = compactUsageIndicator(pct, room);
	return (
		<span
			data-slot="usage-provider-meter"
			className="flex items-center gap-1"
		>
			<span
				data-slot="usage-meter-ring"
				data-level={indicator.level}
				data-pct={indicator.pct ?? undefined}
				className="relative grid size-[22px] shrink-0 place-items-center"
			>
				<UsageRing
					pct={indicator.pct}
					level={indicator.level}
					// One group of models is used up while another has room: an
					// amber track, which still shows at 0%.
					trackClassName={
						room === "some"
							? "stroke-status-warn/50"
							: "stroke-muted-foreground/30"
					}
				/>
				<ProviderGlyph provider={provider} className="relative size-3" />
			</span>
			{indicator.showLabel && indicator.pct != null && (
				<span
					data-slot="usage-meter-label"
					className={cn(
						"font-mono text-[11px] leading-none tabular-nums",
						indicator.level === "danger"
							? "text-status-error"
							: "text-status-warn",
					)}
				>
					{Math.round(indicator.pct)}%
				</span>
			)}
		</span>
	);
}

export function UsageMeterPopover({
	provider,
	pct,
	room,
	hover,
	children,
	dataSlot = "usage-provider-popover",
	triggerRef,
	restoreFocusOnClose = true,
}: {
	provider: Provider;
	pct: number | null;
	room?: GroupRoom;
	hover: UsageHover;
	children: ReactNode;
	dataSlot?: string;
	triggerRef?: Ref<HTMLButtonElement>;
	restoreFocusOnClose?: boolean;
}) {
	const descriptionId = useId();
	const label = t("usage.meter.viewDetails", {
		provider: PROVIDERS[provider].label,
	});
	return (
		<Popover.Root>
			<Titled
				title={<HoverFacts heading={hover.heading} groups={hover.groups} />}
			>
				<Popover.Trigger asChild>
					<button
						ref={triggerRef}
						type="button"
						className="inline-flex h-6 items-center rounded-md px-0.5 outline-none transition-colors hover:bg-glass-tint-hover focus-visible:ring-1 focus-visible:ring-ring"
						aria-label={label}
						aria-describedby={descriptionId}
					>
						<UsageMeter provider={provider} pct={pct} room={room} />
						<span id={descriptionId} className="sr-only">
							{hover.spoken.join(". ")}
						</span>
					</button>
				</Popover.Trigger>
			</Titled>
			<Popover.Portal>
				<Popover.Content
					data-slot={dataSlot}
					aria-label={label}
					side="top"
					align="end"
					sideOffset={MENU_SIDE_OFFSET}
					collisionPadding={8}
					// Opened by mouse, the popover takes focus itself rather than
					// lighting up its refresh button (pointerOpenFocus.ts).
					onOpenAutoFocus={keepPointerOpenFocusOnSurface}
					onCloseAutoFocus={(event) => {
						if (!restoreFocusOnClose) event.preventDefault();
					}}
					// 메뉴와 같은 유리 재질이다. 이 팝오버는 메뉴와 같은 층에 같은
					// 방식으로 떠오르므로(트리거 옆, MENU_SIDE_OFFSET, shadow-menu)
					// 불투명 pane 면이면 그 층에서 혼자 다른 재질로 읽혔다.
					// 치수는 팝오버 것을 그대로 둔다 — 라운드·2단 여백·고정 폭.
					className={cn(
						MENU_GLASS_FILL_CLASS,
						"z-50 w-usage-popover-width max-w-[calc(100vw-16px)] origin-(--radix-popover-content-transform-origin) rounded-usage-popover p-2 text-foreground shadow-menu inset-ring-1 inset-ring-glass-menu-hairline outline-none duration-150 data-[side=top]:slide-in-from-bottom-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 motion-reduce:animate-none motion-reduce:transform-none motion-reduce:duration-0",
					)}
				>
					{children}
				</Popover.Content>
			</Popover.Portal>
		</Popover.Root>
	);
}
