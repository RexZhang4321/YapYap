import { useEffect, useMemo, useRef, useState } from "react";
import type { Kept } from "../dictations.ts";
import { clock, waveform } from "../format.ts";
import { loudness } from "../voiceBars.ts";
import { ConfirmButton, CopyButton } from "./controls.tsx";
import { PauseIcon, PlayIcon, SaveIcon } from "./icons.tsx";
import { useApp } from "./useApp.ts";

const BARS = 46;
const HEIGHT = 26;

/** A recording that is waiting to be turned into words. */
export function Clip({ kept, alone }: { kept: Kept; alone: boolean }) {
  const app = useApp();
  const recording = kept.dictation.recording!;
  const audio = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);
  const [played, setPlayed] = useState(0);
  const [saved, setSaved] = useState<string | null>(null);
  const [url, setUrl] = useState<string>();
  const { heard } = kept.dictation;

  useEffect(() => {
    const address = URL.createObjectURL(recording.wav);
    setUrl(address);
    return () => URL.revokeObjectURL(address);
  }, [recording]);
  const shape = useMemo(
    () => waveform(recording.levels, BARS, loudness),
    [recording],
  );
  const toggle = () => {
    const player = audio.current;
    if (!player) return;
    if (playing) player.pause();
    else void player.play().catch(() => setPlaying(false));
  };
  const save = async () => {
    const done = await app.saveRecording(recording);
    setSaved(done ? "Saved in Downloads." : "Couldn't save it. Try again.");
  };
  return (
    <div className="kept">
      <div className="clip">
        <button
          type="button"
          className="button round"
          aria-label={playing ? "Pause recording" : "Play recording"}
          onClick={toggle}
        >
          {playing ? <PauseIcon /> : <PlayIcon />}
        </button>
        <div className="wave" aria-hidden="true">
          {shape.map((level, index) => (
            <i
              key={index}
              className={index / BARS < played ? "played" : undefined}
              ref={(bar) => {
                if (bar) bar.style.height = `${3 + level * (HEIGHT - 3)}px`;
              }}
            />
          ))}
        </div>
        <span className="length">{clock(recording.seconds)}</span>
        <button
          type="button"
          className="button quiet icon"
          aria-label="Save recording in Downloads"
          title="Save in Downloads"
          onClick={() => void save()}
        >
          <SaveIcon />
        </button>
        {!alone && (
          <ConfirmButton
            label="Discard"
            question="Sure?"
            onConfirm={() => app.dictations.discard(kept.dictation)}
          />
        )}
        <audio
          ref={audio}
          src={url}
          onPlay={() => setPlaying(true)}
          onPause={() => setPlaying(false)}
          onEnded={() => setPlayed(0)}
          onTimeUpdate={(event) =>
            setPlayed(event.currentTarget.currentTime / recording.seconds)
          }
        />
      </div>
      {saved && (
        <p className="hint" role="status">
          {saved}
        </p>
      )}
      {heard && (
        <div className="so-far">
          <p>
            <span className="hint">Words so far: </span>
            {heard}
          </p>
          <CopyButton onCopy={() => app.copy(heard)} />
        </div>
      )}
    </div>
  );
}
