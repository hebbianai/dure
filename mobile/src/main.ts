import "./styles.css";
import { startApp } from "./app";
import { startWhenPicturesKept } from "./appStart";
import { forgetKeptPictures, indexedDbValues } from "./keptPictures";

const root = document.querySelector<HTMLElement>("#root");
if (!root) throw new Error("#root is missing from index.html");
startWhenPicturesKept({
  start: () => startApp(root),
  storage: typeof localStorage === "undefined" ? undefined : localStorage,
  values: indexedDbValues(),
  forget: forgetKeptPictures,
});
