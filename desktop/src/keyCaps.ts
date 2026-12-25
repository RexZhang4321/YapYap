// Mac fonts draw ⌃, ⌥ and ⇧ small and thin next to letters, so they are drawn.
export interface DrawnKey {
  name: string;
  path: string;
}
const drawn: Readonly<Record<string, DrawnKey>> = {
  "⌃": { name: "Control", path: "M3 7.6l3-3 3 3" },
  "⌥": { name: "Option", path: "M1.3 3.2h2.9l3.5 5.8h3M7.6 3.2h3.1" },
  "⇧": { name: "Shift", path: "M6 2L2 6.3h2.2V10h3.6V6.3H10z" },
};
export function drawnKey(key: string): DrawnKey | null {
  return Object.hasOwn(drawn, key) ? drawn[key] : null;
}
