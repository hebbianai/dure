import type * as React from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { Slot } from "radix-ui"
import { Titled } from "@/components/ui/tooltip"

import { cn } from "@/lib/utils"

const buttonVariants = cva(
  // 8px (--radius-md), not 10: a button sits inside surfaces that are
  // themselves 10px (a dialog, a menu), and a control as round as the panel
  // holding it makes the two corners fight (owner report 2026-09-08, the
  // settings panel). It also settles the component against itself — `xs` and
  // `sm` already rounded to --radius-md while `default` and `lg` did not — and
  // matches Figma 17375:198691, where every control in the dialog is
  // `rounded-md` inside a `rounded-lg` container.
  "group/button inline-flex shrink-0 items-center justify-center rounded-md border border-transparent bg-clip-padding text-sm font-medium whitespace-nowrap transition-all outline-none select-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 active:not-aria-[haspopup]:translate-y-px disabled:pointer-events-none disabled:opacity-50 aria-invalid:border-destructive aria-invalid:ring-3 aria-invalid:ring-destructive/20 dark:aria-invalid:border-destructive/50 dark:aria-invalid:ring-destructive/40 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        default: "bg-primary text-primary-foreground hover:bg-primary/80",
        outline:
          "border-border bg-background hover:bg-muted hover:text-foreground aria-expanded:bg-muted aria-expanded:text-foreground dark:border-input dark:bg-input/30 dark:hover:bg-input/50",
        secondary:
          "bg-secondary text-secondary-foreground hover:bg-[color-mix(in_oklch,var(--secondary),var(--foreground)_5%)] aria-expanded:bg-secondary aria-expanded:text-secondary-foreground",
        ghost:
          "hover:bg-muted hover:text-foreground aria-expanded:bg-muted aria-expanded:text-foreground dark:hover:bg-muted/50",
        // Button/Glass — Figma 2629:80448. `default`(채운 primary)와 갈라 두는
        // 이유는 놓이는 자리다: 이 버튼은 사이드바 카드 안에서 바로 위 입력
        // (glass/chrome로 파인 면)과 짝을 이룬다. 파인 면 옆에 뜬 면이 있어야
        // 둘의 관계가 읽히는데, primary는 색으로 튈 뿐 높이가 없다.
        // 면·그림자·안쪽 링은 전부 --glass-shadow-tray 한 토큰이 들고 있다.
        glass:
          "bg-glass-tray text-foreground shadow-tray hover:[background:linear-gradient(var(--glass-tint-hover),var(--glass-tint-hover)),var(--glass-tray)]",
        destructive:
          "bg-destructive/10 text-destructive hover:bg-destructive/20 focus-visible:border-destructive/40 focus-visible:ring-destructive/20 dark:bg-destructive/20 dark:hover:bg-destructive/30 dark:focus-visible:ring-destructive/40",
        // The one intervention a notice asks for, such as resuming an ended
        // session: the attention accent the Work signal pill wears, on a
        // control. Working UI spends colour only here and on danger (SOUL §5).
        attention:
          "border-status-warn/35 bg-status-warn/8 text-status-warn hover:bg-status-warn/15 focus-visible:border-status-warn/50 focus-visible:ring-status-warn/20",
        link: "text-primary underline-offset-4 hover:underline",
      },
      // Every size pins its own line-height. Left to the metric default a
      // 13px label resolves to a 19px line box, and the odd remainder splits
      // 4.5/5.5 above and below the text — a half-pixel asymmetry that renders
      // in the browser, not just in the design tool.
      size: {
        default:
          "h-8 gap-1.5 px-2.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        xs: "h-6 gap-1 rounded-[min(var(--radius-md),10px)] px-2 text-xs leading-4 in-data-[slot=button-group]:rounded-lg has-data-[icon=inline-end]:pr-1.5 has-data-[icon=inline-start]:pl-1.5 [&_svg:not([class*='size-'])]:size-3",
        sm: "h-7 gap-1 rounded-[min(var(--radius-md),12px)] px-2.5 text-xs leading-[18px] in-data-[slot=button-group]:rounded-lg has-data-[icon=inline-end]:pr-1.5 has-data-[icon=inline-start]:pl-1.5 [&_svg:not([class*='size-'])]:size-3.5",
        lg: "h-9 gap-1.5 px-2.5 has-data-[icon=inline-end]:pr-2 has-data-[icon=inline-start]:pl-2",
        icon: "size-8",
        "icon-xs":
          "size-6 rounded-[min(var(--radius-md),10px)] in-data-[slot=button-group]:rounded-lg [&_svg:not([class*='size-'])]:size-3",
        "icon-sm":
          "size-7 rounded-[min(var(--radius-md),12px)] in-data-[slot=button-group]:rounded-lg",
        "icon-lg": "size-9",
      },
      // For a place that can be narrower than the label, such as a status card:
      // the label goes on to the next line where its language breaks, or inside
      // a word that is too long alone, and the button grows with it. On one line
      // it looks as it does without. Where the place is a container, its
      // narrowest widths give the label the room of the icon before it.
      wrap: {
        true: "h-auto max-w-full shrink text-left wrap-anywhere whitespace-normal @max-[120px]:[&>svg]:hidden",
      },
    },
    compoundVariants: [
      { wrap: true, size: "xs", className: "min-h-6 py-0.5" },
      { wrap: true, size: "sm", className: "min-h-7 py-1" },
      { wrap: true, size: "default", className: "min-h-8 py-1" },
      { wrap: true, size: "lg", className: "min-h-9 py-1.5" },
    ],
    defaultVariants: {
      variant: "default",
      size: "default",
    },
  }
)

function cancelActivation(event: React.SyntheticEvent) {
  event.preventDefault()
  event.stopPropagation()
}

function blockActivationKey(event: React.KeyboardEvent) {
  // A menu trigger also opens on the down arrow; elsewhere the arrow stays free.
  const opens =
    event.key === "ArrowDown" && event.currentTarget.hasAttribute("aria-haspopup")
  if (event.key === "Enter" || event.key === " " || opens) cancelActivation(event)
}

const pointerFocus = { preventScroll: true, focusVisible: false }

// Capture before a slotted child or a Radix trigger can act. Keep the submit
// type so Enter in a text field also goes through the cancelled click.
const disabledTrigger = {
  "aria-disabled": true,
  onClickCapture: cancelActivation,
  // Prevent Radix activation but let the press reach the document. Restore
  // focus on a primary press so a popover can dismiss on focus change.
  // Radix otherwise waits for the click that we block above.
  onPointerDownCapture: (event: React.PointerEvent<HTMLElement>) => {
    event.preventDefault()
    if (event.button === 0) event.currentTarget.focus(pointerFocus)
  },
  onKeyDownCapture: blockActivationKey,
  onKeyUpCapture: blockActivationKey,
}

export function ButtonBase({
  asChild,
  title,
  disabled,
  className,
  ...props
}: Omit<React.ComponentProps<"button">, "title"> & {
  asChild?: boolean
  /** The hover: a text, or the rows of HoverFacts. */
  title?: React.ReactNode
}) {
  const Comp = asChild ? Slot.Root : "button"
  const explain = disabled && !!title
  return (
    <Titled title={title}>
      <Comp
        {...props}
        // Empty prevents an ancestor's native title from showing through.
        title={title === undefined ? undefined : ""}
        disabled={explain ? undefined : disabled}
        {...(explain && disabledTrigger)}
        // Keep pointer events without the variant's or caller's hover and press
        // feedback. What says a toggle is on or a menu is open stays.
        className={
          explain
            ? className?.split(" ")
                .filter((token) => !/(^|:)(hover|active):/.test(token))
                .join(" ")
            : className
        }
      />
    </Titled>
  )
}

function Button({
  className,
  variant = "default",
  size = "default",
  wrap,
  title,
  "aria-label": ariaLabel,
  ...props
}: React.ComponentProps<typeof ButtonBase> & VariantProps<typeof buttonVariants>) {
  return (
    <ButtonBase
      data-slot="button"
      data-variant={variant}
      data-size={size}
      className={cn(
        buttonVariants({ variant, size, wrap }),
        props.disabled && "aria-disabled:opacity-50",
        className
      )}
      title={title}
      aria-label={ariaLabel ?? (size?.startsWith("icon") && typeof title === "string" && title ? title : undefined)}
      {...props}
    />
  )
}

// Shared geometry for cancellation and confirmation, including inline prompts.
// `size` is the one thing a consumer may change: an inline confirm inside a
// sidebar list takes xs so its pills weigh what the 13px rows around them do,
// and at xs the dialog-scale minimum width comes off with the size (owner call
// 2026-09-14). Variant and the rest of the geometry stay shared.
function ConfirmationButton({
  variant = "default",
  size = "lg",
  className,
  ...props
}: Omit<React.ComponentProps<typeof Button>, "size" | "variant" | "className"> & {
  variant?: "default" | "glass" | "destructive"
  size?: "lg" | "xs"
  className?: string
}) {
  return (
    <Button
      {...props}
      variant={variant}
      size={size}
      className={cn(size === "lg" && "min-w-20 px-4", className)}
    />
  )
}

export { Button, ConfirmationButton };
