interface Beginning {
  text: string;
  kind: string;
  part: string;
}
export function idBeginning(text: string): Beginning | null;
export function beginsWith(id: string, beginning: Beginning | null): boolean;
export function shortIds(ids: Iterable<string>): (id: string) => string;
export function shortId(id: string): string;
export function shortForm(id: string): boolean;
export function nameOrShortId(name: string, id: string, show?: (id: string) => string): string;
