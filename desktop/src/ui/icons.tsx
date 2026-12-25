import type { ReactNode } from "react";

function Icon({ children }: { children: ReactNode }) {
  return (
    <svg viewBox="0 0 16 16" aria-hidden="true">
      {children}
    </svg>
  );
}

export const Tick = () => (
  <svg viewBox="0 0 24 24" aria-hidden="true">
    <path className="tick" d="M5 12.8l4.6 4.6L19 7.6" />
  </svg>
);
export const BackIcon = () => (
  <Icon>
    <path d="M10 3L5 8l5 5" />
  </Icon>
);
export const DownIcon = () => (
  <Icon>
    <path d="M4 6l4 4 4-4" />
  </Icon>
);
export const MicrophoneIcon = () => (
  <Icon>
    <rect x="5.6" y="1.6" width="4.8" height="8" rx="2.4" />
    <path d="M3 7.6a5 5 0 0 0 10 0M8 12.6v2" />
  </Icon>
);
export const SettingsIcon = () => (
  <Icon>
    <path d="M2 5h6M12 5h2M2 11h2M8 11h6" />
    <circle cx="10" cy="5" r="1.9" />
    <circle cx="6" cy="11" r="1.9" />
  </Icon>
);
export const SaveIcon = () => (
  <Icon>
    <path d="M8 2v8M4.6 6.9L8 10.3l3.4-3.4M2.8 13.4h10.4" />
  </Icon>
);
export const PlayIcon = () => (
  <svg viewBox="0 0 12 12" aria-hidden="true" className="solid">
    <path d="M2.6 1l8 5-8 5z" />
  </svg>
);
export const PauseIcon = () => (
  <svg viewBox="0 0 12 12" aria-hidden="true" className="solid">
    <path d="M2 1.4h2.8v9.2H2zM7.2 1.4H10v9.2H7.2z" />
  </svg>
);
