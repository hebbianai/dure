import { createContext } from "react";

/** Whether anything may move without end: a working agent's breath, the light
 * in its line, a connecting mark's pulse, a loader. Each window says no while
 * it is not in front (`WindowMotion`), because the window server and the GPU
 * draw every frame of every one of them, whether or not a person looks (#1599).
 *
 * What rests keeps its colour and its words, so a state still reads. */
export const EndlessMotion = createContext(true);
