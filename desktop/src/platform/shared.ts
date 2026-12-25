const printed: Readonly<Record<string, string>> = {
  Up: "↑",
  Down: "↓",
  Left: "←",
  Right: "→",
  PageUp: "Page Up",
  PageDown: "Page Down",
};

/** The parts of a stored shortcut, each under its name on this platform. */
export function named(
  shortcut: string,
  names: Readonly<Record<string, string>>,
): string[] {
  return shortcut
    .split("+")
    .filter(Boolean)
    .map((part) => names[part] ?? printed[part] ?? part);
}
