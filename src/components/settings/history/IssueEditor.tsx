import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type HistoryEntry, type HistoryIssue } from "@/bindings";
import { notify } from "@/stores/noticeStore";
import { Button } from "../../ui/Button";
import { Textarea } from "../../ui/Textarea";

const ISSUES: HistoryIssue[] = ["failed", "inaccurate"];

// Flags an entry as failed or inaccurate, with a note and, for an
// inaccurate one, what was actually said.
export const IssueEditor: React.FC<{
  entry: HistoryEntry;
  onClose: () => void;
}> = ({ entry, onClose }) => {
  const { t } = useTranslation();
  const [issue, setIssue] = useState<HistoryIssue>(
    entry.issue ?? (entry.transcription_text.trim() ? "inaccurate" : "failed"),
  );
  const [note, setNote] = useState(entry.issue_note ?? "");
  const [expected, setExpected] = useState(
    entry.expected_text ?? entry.transcription_text,
  );
  const [saving, setSaving] = useState(false);

  const save = async (next: HistoryIssue | null) => {
    setSaving(true);
    try {
      const result = await commands.setHistoryEntryIssue(
        entry.id,
        next,
        note,
        next === "inaccurate" && expected !== entry.transcription_text
          ? expected
          : null,
      );
      if (result.status !== "ok") throw new Error(result.error);
      onClose();
    } catch (error) {
      console.error("Failed to flag history entry:", error);
      notify({ title: t("settings.history.issue.saveError") });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="w-full flex flex-col gap-2 rounded-lg border border-line p-3">
      <div className="flex items-center gap-2">
        {ISSUES.map((option) => (
          <Button
            key={option}
            size="sm"
            variant={issue === option ? "primary-soft" : "secondary"}
            onClick={() => setIssue(option)}
          >
            {t(`settings.history.issue.${option}`)}
          </Button>
        ))}
      </div>
      <Textarea
        variant="compact"
        value={note}
        onChange={(e) => setNote(e.target.value)}
        placeholder={t("settings.history.issue.notePlaceholder")}
        autoFocus
      />
      {issue === "inaccurate" && (
        <label className="flex flex-col gap-1 text-xs text-ink-3">
          {t("settings.history.issue.expectedLabel")}
          <Textarea
            variant="compact"
            value={expected}
            onChange={(e) => setExpected(e.target.value)}
          />
        </label>
      )}
      <div className="flex items-center justify-end gap-2">
        {entry.issue && (
          <Button
            size="sm"
            variant="danger-ghost"
            disabled={saving}
            onClick={() => save(null)}
          >
            {t("settings.history.issue.remove")}
          </Button>
        )}
        <Button size="sm" variant="ghost" disabled={saving} onClick={onClose}>
          {t("settings.history.issue.cancel")}
        </Button>
        <Button
          size="sm"
          variant="primary"
          disabled={saving}
          onClick={() => save(issue)}
        >
          {t("settings.history.issue.save")}
        </Button>
      </div>
    </div>
  );
};

// What a flagged entry shows under its text while the editor is closed.
export const IssueSummary: React.FC<{ entry: HistoryEntry }> = ({ entry }) => {
  const { t } = useTranslation();
  if (!entry.issue) return null;
  return (
    <div className="w-full flex flex-col gap-1 text-xs text-ink-3">
      <p className="select-text whitespace-pre-wrap break-words">
        <span className="font-medium text-logo-primary">
          {t(`settings.history.issue.${entry.issue}`)}
        </span>
        {entry.issue_note && <span> · {entry.issue_note}</span>}
      </p>
      {entry.expected_text && (
        <p className="select-text whitespace-pre-wrap break-words">
          {t("settings.history.issue.expectedSummary", {
            text: entry.expected_text,
          })}
        </p>
      )}
    </div>
  );
};
