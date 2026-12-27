// 평탄화된 설정 페이지의 뼈대 — 작은 섹션 라벨 + 설정 행.
// 시안 2524:64419(일반)에서 처음 나왔고 2524:60682(터미널)이 같은 문법을 쓴다.
// FlatRow(카드 안 행)와 달리 카드가 없는 페이지를 전제한다.

import type { settingsEnglishTranslations } from "@/locales/en/settings";
import { Switch } from "@/components/ui/switch";
import { t } from "@/lib/i18n";
import { cn } from "@/lib/utils";

export function SectionTitle({ title, desc }: { title: string; desc?: string }) {
  return (
    <div className="flex flex-col gap-2">
      <h3 data-setting={title} className="text-[11px] leading-[18px] font-medium text-muted-foreground">
        {title}
      </h3>
      {desc && <p className="text-xs text-muted-foreground">{desc}</p>}
    </div>
  );
}

/** The first section leaves space below the page title. Later sections have a divider. */
export function SettingsSection({
  label,
  first,
  className,
  children,
}: {
  label?: string;
  first?: boolean;
  /** Content-column overrides — adopters keep their own row gap here
   *  (tailwind-merge lets e.g. `gap-4`/`gap-0` win over the base `gap-6`). */
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <section
      className={cn(
        "flex w-full flex-col gap-3",
        first ? "pt-2 pb-6" : "border-t border-border py-6",
      )}
    >
      {label && <SectionTitle title={label} />}
      <div className={cn("flex w-full flex-col gap-6", className)}>{children}</div>
    </section>
  );
}

/** 설정 한 줄 — 왼쪽 라벨(+설명), 오른쪽 컨트롤.
 *
 *  정렬은 컨트롤의 덩치를 따른다(시안): 스위치는 20px밖에 안 돼 제목 줄에
 *  붙이고, 상자형 컨트롤(선택·탭·인풋)은 두 줄 높이의 가운데에 놓는다. */
export function SettingRow({
  title,
  shownTitle = title,
  desc,
  leading,
  align = "start",
  wrapsNarrow = false,
  children,
}: {
  title: string;
  /** The title as drawn, where it is a name that breaks in its own way. */
  shownTitle?: React.ReactNode;
  /** A string, or a node when the value wants its own type (a mono path). */
  desc?: React.ReactNode;
  /** In a narrow container, puts the control below a title that doesn't fit
   *  beside it, and gives `desc` the row's full width below both: for a
   *  server's name and address, which would break beside the control. */
  wrapsNarrow?: boolean;
  /** Glyph seated on the title line, before the text (e.g. a provider logo).
   *  Size only — the glyph owns its own color. */
  leading?: React.ReactNode;
  align?: "start" | "center";
  children?: React.ReactNode;
}) {
  return (
    <div
      data-setting={title}
      className={cn(
        "flex w-full gap-3",
        align === "center" ? "items-center" : "items-start",
        wrapsNarrow && "@max-md:flex-wrap @max-md:gap-y-1.5",
      )}
    >
      <div
        className={cn(
          "flex min-w-0 flex-1 flex-col gap-1.5",
          wrapsNarrow && "@max-md:contents",
        )}
      >
        <span
          className={cn(
            "flex items-center gap-1.5 text-sm leading-snug font-medium text-foreground",
            wrapsNarrow &&
              "@max-md:min-w-fit @max-md:flex-auto @max-md:py-1.5",
          )}
        >
          {leading}
          <span className={cn("min-w-0 break-words", wrapsNarrow && "@max-md:wrap-anywhere")}>
            {shownTitle}
          </span>
        </span>
        {desc && (
          <p
            className={cn(
              "break-words text-xs text-muted-foreground",
              wrapsNarrow && "@max-md:order-last @max-md:basis-full",
            )}
          >
            {desc}
          </p>
        )}
      </div>
      {children && <div className="shrink-0">{children}</div>}
    </div>
  );
}

type SwitchName<K> = K extends `settings.${infer Name}.title`
  ? `settings.${Name}.desc` extends keyof typeof settingsEnglishTranslations ? Name : never
  : never;

/** The visible label is also the search target and the switch's accessible name. */
export function SettingSwitch({ name, checked, onChange }: {
  name: SwitchName<keyof typeof settingsEnglishTranslations>;
  checked: boolean;
  onChange: (value: boolean) => void;
}) {
  const title = t(`settings.${name}.title`);
  return (
    <SettingRow title={title} desc={t(`settings.${name}.desc`)}>
      <Switch checked={checked} aria-label={title} onCheckedChange={onChange} />
    </SettingRow>
  );
}
