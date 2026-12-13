// The language picker's options: the default, then every language of the app
// under its own name.
import { SelectOption } from "@/components/ui/select-field";
import { t } from "@/lib/i18n";
import { LANGUAGES } from "@/locales/languages";

export function LanguageSelectOptions() {
  return (
    <>
      <SelectOption value="system">{t("settings.language.defaultEnglish")}</SelectOption>
      {LANGUAGES.map(({ id, name }) => (
        <SelectOption key={id} value={id}>
          {name}
        </SelectOption>
      ))}
    </>
  );
}
