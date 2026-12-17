import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  DiffReviewCapabilityCache,
  probesOnList,
  standaloneDiffKey,
  type DiffReviewCapability,
  type StandaloneDiffSource,
} from "@/lib/scm/review/diffReviewCapability";
import { probeDiffReviewSource } from "@/lib/scm/review/diffReviewReader";

const capabilityCache = new DiffReviewCapabilityCache();

function sameCapability(
  left: DiffReviewCapability | undefined,
  right: DiffReviewCapability,
): boolean {
  return (
    left?.status === right.status &&
    (left.status !== "available" ||
      (right.status === "available" && left.worktreePath === right.worktreePath))
  );
}

/** Answers whether each standalone session's Diff source can be reviewed, by
 *  its source's key (`standaloneDiffKey`). Sources `probesOnList` allows are
 *  probed as soon as they are listed; the rest when the menu wiring calls
 *  `probe`, whose answer lands in the same map. */
export function useDiffReviewCapabilities(sources: readonly StandaloneDiffSource[]) {
  const signature = JSON.stringify([
    ...new Map(
      sources
        .filter((source) => source.cwd.trim())
        .map((source) => [standaloneDiffKey(source), source]),
    ).values(),
  ]);
  const wanted = useMemo(() => JSON.parse(signature) as StandaloneDiffSource[], [signature]);
  const wantedRef = useRef<ReadonlySet<string>>(new Set(wanted.map(standaloneDiffKey)));
  const [capabilities, setCapabilities] = useState<
    ReadonlyMap<string, DiffReviewCapability>
  >(() => new Map());

  const publish = useCallback((key: string, capability: DiffReviewCapability) => {
    if (!wantedRef.current.has(key)) return;
    setCapabilities((current) => {
      if (sameCapability(current.get(key), capability)) return current;
      const next = new Map(current);
      next.set(key, capability);
      return next;
    });
  }, []);

  const probe = useCallback(
    async (source: StandaloneDiffSource) => {
      const key = standaloneDiffKey(source);
      if (!wantedRef.current.has(key)) return;
      const cached = capabilityCache.read(source);
      if (cached) {
        publish(key, cached);
      } else {
        // An expired answer stays withdrawn until the new probe finishes.
        setCapabilities((current) => {
          if (!current.has(key)) return current;
          const next = new Map(current);
          next.delete(key);
          return next;
        });
      }
      publish(key, await capabilityCache.probe(source, probeDiffReviewSource));
    },
    [publish],
  );

  useLayoutEffect(() => {
    wantedRef.current = new Set(wanted.map(standaloneDiffKey));
    setCapabilities((current) => {
      const next = new Map<string, DiffReviewCapability>();
      for (const source of wanted) {
        const capability = capabilityCache.read(source);
        if (capability) next.set(standaloneDiffKey(source), capability);
      }
      if (
        current.size === next.size &&
        [...next].every(([key, value]) => sameCapability(current.get(key), value))
      ) {
        return current;
      }
      return next;
    });
  }, [wanted]);

  useEffect(() => {
    let cancelled = false;
    for (const source of wanted.filter(probesOnList)) {
      void capabilityCache.probe(source, probeDiffReviewSource).then((capability) => {
        if (!cancelled) publish(standaloneDiffKey(source), capability);
      });
    }
    return () => {
      cancelled = true;
    };
  }, [wanted, publish]);

  return { capabilities, probe };
}
