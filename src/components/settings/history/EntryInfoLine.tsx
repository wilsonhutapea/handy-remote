import React from "react";
import { Mic, Sparkle, Timer } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { HistoryEntry } from "@/bindings";
import { engineLabel, formatLatency } from "./engineLabel";
import type { PostProcessStatus } from "./postProcessStatus";

const Dot: React.FC = () => (
  <span aria-hidden className="shrink-0">
    ·
  </span>
);

/**
 * How an entry was made: dictation time, transcription model, cleanup, and
 * the toggle between the cleaned and original text. Renders nothing when
 * none of it was recorded.
 */
export const EntryInfoLine: React.FC<{
  entry: HistoryEntry;
  status: PostProcessStatus;
  showOriginal: boolean;
  onToggleOriginal: () => void;
}> = ({ entry, status, showOriginal, onToggleOriginal }) => {
  const { t, i18n } = useTranslation();
  const engine = engineLabel(entry.engine_host, entry.engine_model);
  const time = (ms: number | null) =>
    ms === null ? null : formatLatency(ms, i18n.language);

  const parts: React.ReactNode[] = [];
  if (entry.latency_ms !== null) {
    parts.push(
      <span
        key="latency"
        className="flex items-center gap-1 shrink-0"
        title={t("settings.history.latencyTooltip")}
      >
        <Timer width={14} height={14} className="shrink-0" />
        {time(entry.latency_ms)}
      </span>,
    );
  }
  if (engine) {
    parts.push(
      <span
        key="engine"
        className="flex items-center gap-1 min-w-0"
        title={t("settings.history.transcribedBy", {
          name:
            entry.engine_host && entry.engine_model
              ? t("settings.history.engineTooltip", {
                  model: entry.engine_model,
                  host: entry.engine_host,
                })
              : engine,
        })}
      >
        <Mic width={14} height={14} className="shrink-0" />
        <span className="truncate">{engine}</span>
      </span>,
    );
  }
  if (status) {
    const cleanupTime = time(status.ms);
    const label =
      status.kind === "cleaned"
        ? (status.model ?? t("settings.history.cleaned"))
        : t("settings.history.cleanupFailed");
    parts.push(
      <span
        key="cleanup"
        className={`flex items-center gap-1 min-w-0 ${
          status.kind === "failed" ? "text-error" : ""
        }`}
        title={
          status.kind === "cleaned"
            ? status.model
              ? t("settings.history.cleanedBy", { model: status.model })
              : t("settings.history.cleaned")
            : t("settings.history.cleanupFailedTooltip")
        }
      >
        <Sparkle
          width={14}
          height={14}
          className={`shrink-0 ${
            status.kind === "cleaned" ? "text-logo-primary" : ""
          }`}
          fill="currentColor"
        />
        <span className="truncate">
          {cleanupTime
            ? t("settings.history.withDuration", {
                label,
                time: cleanupTime,
              })
            : label}
        </span>
      </span>,
    );
  }
  if (status?.kind === "cleaned") {
    parts.push(
      <button
        key="toggle"
        type="button"
        onClick={onToggleOriginal}
        className="shrink-0 font-medium hover:text-logo-primary cursor-pointer"
      >
        {showOriginal
          ? t("settings.history.showCleaned")
          : t("settings.history.showOriginal")}
      </button>,
    );
  }
  if (parts.length === 0) return null;

  return (
    // mt-3 plus the parent's gap-1 matches the date row's visual distance above the text.
    <div className="mt-3 flex items-center gap-2 min-w-0 w-full text-sm text-ink-3">
      {parts.flatMap((part, i) =>
        i === 0 ? [part] : [<Dot key={`dot-${i}`} />, part],
      )}
    </div>
  );
};
