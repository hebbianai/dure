import { create } from "zustand";
import { persist } from "zustand/middleware";
import { asRecord } from "@/lib/payloadGuards";
import { convergeDurableRecord, createFieldwiseDurableStateConvergence } from "@/lib/persistence/durableWriteCoordinator";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";
import { noChoices, sectionName, type WorkListChoices } from "@/lib/work/workSections";

const key = "agent-ide-work-list";
export const workListStorage = createReferenceAwareLocalStorage<WorkListChoices>({
	convergeState: createFieldwiseDurableStateConvergence<WorkListChoices>({
		sections: convergeDurableRecord,
		hidden: convergeDurableRecord,
		unread: convergeDurableRecord,
		folded: convergeDurableRecord,
	}),
});

function entries(value: unknown, section = false): Record<string, string> {
	return Object.fromEntries(Object.entries(asRecord(value) ?? {}).flatMap(([key, text]) =>
		typeof text === "string" && (!section || sectionName(text) === text) ? [[key, text]] : [],
	));
}

export const useWorkListChoices = create<WorkListChoices>()(
	persist(() => noChoices, {
		name: key,
		version: 1,
		storage: workListStorage,
		merge: (persisted) => {
			const doc = asRecord(persisted);
			return {
				sections: entries(doc?.sections, true),
				hidden: entries(doc?.hidden),
				unread: entries(doc?.unread),
				folded: entries(doc?.folded),
			};
		},
	}),
);

if (typeof window !== "undefined") {
	window.addEventListener("storage", (event) => {
		if (event.key === key) void workListStorage.reconcile(key).then(
			() => useWorkListChoices.persist.rehydrate(),
			() => undefined,
		);
	});
}
