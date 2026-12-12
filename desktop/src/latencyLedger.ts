import type { CleanupDecision, TranscriptSource } from "./autoDecision.ts";
import type { ProcessingTimings } from "./processingTimings.ts";

// A local running tally of how long optional passes take and how often the
// automatic decision skipped them. Durations and counts only: never text,
// audio, reasons tied to content, or anything sent off the device.
export const latencyLedgerKey = "com.jingxuan-zhang.yapyap/latency-ledger";

export interface LatencyLedgerData {
  dictations: number;
  decisionMs: number;
  cleanupRuns: number;
  cleanupMs: number;
  cleanupSkipped: number;
  fullAudioRuns: number;
  fullAudioMs: number;
  liveUsed: number;
  liveFallbacks: number;
}

const empty = (): LatencyLedgerData => ({
  dictations: 0, decisionMs: 0, cleanupRuns: 0, cleanupMs: 0, cleanupSkipped: 0,
  fullAudioRuns: 0, fullAudioMs: 0, liveUsed: 0, liveFallbacks: 0,
});

export function parseLedger(raw: string | null): LatencyLedgerData {
  const result = empty();
  try {
    const value: unknown = JSON.parse(raw ?? "{}");
    if (!value || typeof value !== "object" || Array.isArray(value)) return result;
    for (const key of Object.keys(result) as (keyof LatencyLedgerData)[]) {
      const saved = (value as Record<string, unknown>)[key];
      if (typeof saved === "number" && Number.isFinite(saved) && saved >= 0) result[key] = saved;
    }
  } catch { /* A damaged tally restarts from zero. */ }
  return result;
}

export interface CompletedDictation {
  metrics: ProcessingTimings;
  autoDecide: boolean;
  cleanupDecision: CleanupDecision | null;
  transcriptSource: TranscriptSource | null;
}

export function recordDictation(data: LatencyLedgerData, run: CompletedDictation): LatencyLedgerData {
  if (!run.autoDecide) return data;
  const next = { ...data, dictations: data.dictations + 1 };
  const decision = run.metrics.duration("decision");
  if (decision !== null) next.decisionMs += decision;
  const cleanup = run.metrics.duration("cleanup");
  if (cleanup !== null) { next.cleanupRuns += 1; next.cleanupMs += cleanup; }
  if (run.cleanupDecision && !run.cleanupDecision.run) next.cleanupSkipped += 1;
  const transcription = run.metrics.duration("transcription");
  if (transcription !== null) { next.fullAudioRuns += 1; next.fullAudioMs += transcription; }
  if (run.transcriptSource === "live") next.liveUsed += 1;
  if (run.transcriptSource === "full_audio_fallback") next.liveFallbacks += 1;
  return next;
}

const average = (total: number, count: number) => (count ? total / count : null);

// Estimated wait avoided: each skipped pass is valued at the average time the
// same pass took when it did run on this device.
export function estimatedSavedMs(data: LatencyLedgerData): number | null {
  const cleanup = average(data.cleanupMs, data.cleanupRuns);
  const fullAudio = average(data.fullAudioMs, data.fullAudioRuns);
  if (cleanup === null && fullAudio === null) return null;
  return (cleanup ?? 0) * data.cleanupSkipped + (fullAudio ?? 0) * data.liveUsed - data.decisionMs;
}

export function summarizeLedger(data: LatencyLedgerData): string {
  if (!data.dictations) return "Automatic decisions have not run yet.";
  const parts = [`${data.dictations} automatic ${data.dictations === 1 ? "dictation" : "dictations"}`];
  parts.push(`cleanup ran ${data.cleanupRuns}, skipped ${data.cleanupSkipped}`);
  if (data.liveUsed || data.liveFallbacks)
    parts.push(`live words used ${data.liveUsed}, full audio fallback ${data.liveFallbacks}`);
  const cleanupAvg = average(data.cleanupMs, data.cleanupRuns);
  if (cleanupAvg !== null) parts.push(`cleanup averages ${(cleanupAvg / 1000).toFixed(2)} s`);
  const fullAvg = average(data.fullAudioMs, data.fullAudioRuns);
  if (fullAvg !== null) parts.push(`full audio averages ${(fullAvg / 1000).toFixed(2)} s`);
  const saved = estimatedSavedMs(data);
  if (saved !== null) parts.push(`about ${(Math.max(0, saved) / 1000).toFixed(1)} s of waiting avoided`);
  return parts.join(" · ") + ".";
}
