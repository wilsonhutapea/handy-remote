import type { HistoryEntry } from "@/bindings";

export type PostProcessStatus =
  | { kind: "cleaned"; text: string; model: string | null; ms: number | null }
  | { kind: "failed"; ms: number | null }
  | null;

/**
 * Whether post-processing rewrote an entry, was asked for and failed, or
 * never ran. A failed transcription has no text to clean, so it gets `null`.
 */
export function postProcessStatus(
  entry: Pick<
    HistoryEntry,
    | "transcription_text"
    | "post_processed_text"
    | "post_process_requested"
    | "post_process_model"
    | "post_process_ms"
  >,
): PostProcessStatus {
  if (entry.post_processed_text !== null) {
    return {
      kind: "cleaned",
      text: entry.post_processed_text,
      model: entry.post_process_model,
      ms: entry.post_process_ms,
    };
  }
  if (entry.post_process_requested && entry.transcription_text.trim()) {
    return { kind: "failed", ms: entry.post_process_ms };
  }
  return null;
}
