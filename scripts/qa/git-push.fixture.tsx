import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import { usePushReview } from "@/components/scm/PushReview";
import { ensureLangLoaded, setLang } from "@/lib/i18n";
import "@/index.css";

const scene = new URLSearchParams(location.search).get("scene") ?? "public-en";
const lang = scene.endsWith("-ko") ? "ko" : "en";
const state = scene.slice(0, -3);
await ensureLangLoaded(lang);
setLang(lang);
document.documentElement.lang = lang;
const many = state === "unknown" || state === "unchecked-many";
const commits = (many ? ["2814baca", "762ca871", "c1a125be", "e35ae474", "5192aee0"] : ["2814baca"])
  .map((id) => id.repeat(5));

function PushFixture() {
  const { review, feedback } = usePushReview(undefined);
  useEffect(() => {
    if (state === "internal") review.published({ visibility: "internal", count: commits.length, commits });
    else if (state === "force-checking") void review.ask(new Promise<null>(() => {}), true, false);
    else void review.ask({
      visibility: many ? "unknown" : "public",
      count: commits.length,
      commits,
      ...(state.startsWith("unchecked") ? { historyUnchecked: true } : {}),
    }, state === "force", false);
  }, [review]);
  return <div className="max-w-sm">{feedback}</div>;
}

createRoot(document.getElementById("root")!).render(<PushFixture />);
