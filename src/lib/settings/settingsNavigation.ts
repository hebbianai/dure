import type { Provider } from "@/types";

export type AgentPart = "installed" | "install" | "next" | "actions" | "add" | "rule" | "reset"
  | "projectAccounts" | "details" | "permissions" | "pane" | "resumeChoice" | "workingAgents" | "heavyTurns" | "trusted";
export type SearchEntry = string | { label: string; keywords?: string[]; part?: AgentPart; provider?: Provider };

interface SettingsNavigationItem<Id extends string, Icon> {
  id: Id;
  icon: Icon;
  label: string;
  sections?: Partial<Record<Id, SearchEntry[]>>;
  part?: AgentPart;
  provider?: Provider;
  target?: Id;
}

export interface SettingsNavigationGroup<Id extends string, Icon> {
  group: string;
  items: readonly SettingsNavigationItem<Id, Icon>[];
}

/** An old route names either a page or a section of its new owner. */
export function settingsPageFor<Id extends string, Icon>(
  groups: readonly SettingsNavigationGroup<Id, Icon>[],
  route: Id,
) {
  return groups.flatMap(group => group.items)
    .find(item => item.id === route || item.sections?.[route] !== undefined)?.id;
}

/** Search the labels without mounting pages that probe hosts or scan usage. */
export function filterSettingsNavigation<Id extends string, Icon>(
  groups: readonly SettingsNavigationGroup<Id, Icon>[],
  query: string,
): readonly SettingsNavigationGroup<Id, Icon>[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return groups;

  const matches = (text: string) => text.toLowerCase().includes(needle);
  const results: SettingsNavigationGroup<Id, Icon>[] = [];
  for (const { group, items } of groups) {
    const pages = items.filter(item => matches(group) || matches(item.label));
    if (pages.length) results.push({ group, items: pages });
    for (const item of items) {
      const hits = new Map<string, SettingsNavigationItem<Id, Icon>>();
      for (const [target, words] of Object.entries(item.sections ?? {}) as [Id, SearchEntry[]][]) {
        for (const word of words) {
          const result = typeof word === "string" ? { label: word } : word;
          const { label } = result;
          if (label !== item.label && (matches(label) || result.keywords?.some(matches)))
            hits.set(label, { ...item, target, ...result });
        }
      }
      if (hits.size) results.push({ group: item.label, items: [...hits.values()] });
    }
  }
  const exact = (label: string) => Number(label.toLowerCase() === needle);
  for (const group of results) {
    group.items = [...group.items].sort((a, b) => exact(b.label) - exact(a.label));
  }
  return results.sort((a, b) => exact(b.items[0].label) - exact(a.items[0].label));
}
