import { createContext } from "react";

/** Since when, on the page's clock (`performance.now()`), things inside move
 * without end: a working agent's breath, the light in its line, a connecting
 * mark's pulse, a loader. `null` while they rest: each window says so while it
 * is not in front (`WindowMotion`), because the window server and the GPU draw
 * every frame of every one of them, whether or not a person looks (#1599).
 *
 * What rests keeps its colour, words and shape, so a state still reads. */
export const EndlessMotion = createContext<number | null>(0);
