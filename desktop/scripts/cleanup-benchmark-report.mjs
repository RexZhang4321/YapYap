// Summarize `cargo test cleanup_latency_benchmark -- --ignored --nocapture`
// output (YAPYAP_BENCH lines) against the on-device rules.
// Usage: node --experimental-transform-types scripts/cleanup-benchmark-report.mjs bench.log
import { readFileSync } from "node:fs";
import { decideCleanup } from "../src/autoDecision.ts";

const samples = JSON.parse(readFileSync(new URL("./fixtures/cleanup-benchmark-samples.json", import.meta.url), "utf8"));
const rows = readFileSync(process.argv[2], "utf8").split(/\r?\n/)
  .filter(line => line.includes("YAPYAP_BENCH "))
  .map(line => JSON.parse(line.slice(line.indexOf("YAPYAP_BENCH ") + 13)));
const ok = rows.filter(r => !r.deciderError && !r.cleanupError);
const pct = (values, p) => {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length))];
};
const fmt = values => `p50 ${(pct(values, 50) / 1000).toFixed(2)} s, p90 ${(pct(values, 90) / 1000).toFixed(2)} s, mean ${(values.reduce((a, b) => a + b, 0) / values.length / 1000).toFixed(2)} s`;
const strategies = {
  "No cleanup": () => 0,
  "Always clean": r => r.cleanupMs,
  "AI decider + clean if YES": r => r.deciderMs + (r.deciderYes ? r.cleanupMs : 0),
  "On-device rules + clean if needed": r => (decideCleanup(samples[r.sample]).run ? r.cleanupMs : 0),
};
console.log(`${ok.length} measured runs (${rows.length - ok.length} errored), ${samples.length} samples\n`);
for (const [name, cost] of Object.entries(strategies)) console.log(`${name.padEnd(36)} ${fmt(ok.map(cost))}`);
console.log("\nPer sample: local rule / AI decider / cleanup changed text / edit accepted by safety check");
samples.forEach((text, i) => {
  const runs = ok.filter(r => r.sample === i);
  const yes = runs.filter(r => r.deciderYes).length;
  const changed = runs.filter(r => r.cleanupChanged).length;
  const accepted = runs.filter(r => r.cleanupAccepted ?? r.cleanupPreserved).length;
  const local = decideCleanup(text);
  console.log(`${String(i).padStart(2)} local ${local.run ? "clean" : "skip "} (${local.reason}) · AI yes ${yes}/${runs.length} · changed ${changed}/${runs.length} · accepted ${accepted}/${runs.length} · "${text.slice(0, 50)}"`);
  const edited = runs.find(r => r.cleaned)?.cleaned;
  if (edited && edited.trim() !== text.trim()) console.log(`     → ${edited}`);
});
