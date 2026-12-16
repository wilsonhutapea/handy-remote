import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { SettingContainer } from "../ui/SettingContainer";
import { Input } from "../ui/Input";
import { Slider } from "../ui/Slider";
import { Dropdown } from "../ui/Dropdown";
import { useSettings } from "../../hooks/useSettings";
import type { RemoteApi, RemoteUploadFormat } from "@/bindings";

interface RemoteTranscriptionProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const RemoteTranscription: React.FC<RemoteTranscriptionProps> =
  React.memo(({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating, refreshSettings } =
      useSettings();

    const enabled = getSetting("remote_transcription_enabled") ?? false;
    const api = getSetting("remote_transcription_api") ?? "open_ai";
    const azure = api === "azure_speech";
    const url = getSetting("remote_transcription_url") ?? "";
    const apiKey = getSetting("remote_transcription_api_key") ?? "";
    const model = getSetting("remote_transcription_model") ?? "whisper-1";
    const uploadFormat =
      getSetting("remote_transcription_upload_format") ?? "flac";
    const fallback = getSetting("remote_transcription_fallback") ?? true;
    const busyTimeoutMs =
      getSetting("remote_transcription_busy_timeout_ms") ?? 0;
    const [localUrl, setLocalUrl] = useState(url);
    const [localApiKey, setLocalApiKey] = useState(apiKey);
    const [localModel, setLocalModel] = useState(model);

    useEffect(() => {
      setLocalUrl(url);
    }, [url]);

    useEffect(() => {
      setLocalApiKey(apiKey);
    }, [apiKey]);

    useEffect(() => {
      setLocalModel(model);
    }, [model]);

    return (
      <>
        <ToggleSwitch
          checked={enabled}
          onChange={(enabled) =>
            updateSetting("remote_transcription_enabled", enabled)
          }
          isUpdating={isUpdating("remote_transcription_enabled")}
          label={t("settings.remoteTranscription.enabled.label")}
          description={t("settings.remoteTranscription.enabled.description")}
          descriptionMode={descriptionMode}
          grouped={grouped}
        />
        {enabled && (
          <SettingContainer
            title={t("settings.remoteTranscription.api.title")}
            description={t("settings.remoteTranscription.api.description")}
            descriptionMode={descriptionMode}
            grouped={grouped}
          >
            <Dropdown
              options={[
                {
                  value: "open_ai",
                  label: t("settings.remoteTranscription.api.openAi"),
                },
                {
                  value: "azure_speech",
                  label: t("settings.remoteTranscription.api.azureSpeech"),
                },
              ]}
              selectedValue={api}
              onSelect={async (value) => {
                await updateSetting(
                  "remote_transcription_api",
                  value as RemoteApi,
                );
                // The backend swapped in the URL, key and model saved for this type.
                await refreshSettings();
              }}
              disabled={isUpdating("remote_transcription_api")}
            />
          </SettingContainer>
        )}
        {enabled && (
          <SettingContainer
            title={t("settings.remoteTranscription.url.title")}
            description={t(
              azure
                ? "settings.remoteTranscription.url.descriptionAzure"
                : "settings.remoteTranscription.url.description",
            )}
            descriptionMode={descriptionMode}
            grouped={grouped}
          >
            <Input
              type="text"
              value={localUrl}
              onChange={(event) => setLocalUrl(event.target.value)}
              onBlur={() => {
                if (localUrl !== url) {
                  updateSetting("remote_transcription_url", localUrl.trim());
                }
              }}
              placeholder={
                azure
                  ? "https://<name>.cognitiveservices.azure.com"
                  : "http://127.0.0.1:8000/v1"
              }
              variant="compact"
              disabled={isUpdating("remote_transcription_url")}
              className="flex-1 min-w-[280px]"
            />
          </SettingContainer>
        )}
        {enabled && (
          <SettingContainer
            title={t("settings.remoteTranscription.apiKey.title")}
            description={t(
              azure
                ? "settings.remoteTranscription.apiKey.descriptionAzure"
                : "settings.remoteTranscription.apiKey.description",
            )}
            descriptionMode={descriptionMode}
            grouped={grouped}
          >
            <Input
              type="password"
              value={localApiKey}
              onChange={(event) => setLocalApiKey(event.target.value)}
              onBlur={() => {
                if (localApiKey !== apiKey) {
                  updateSetting(
                    "remote_transcription_api_key",
                    localApiKey.trim(),
                  );
                }
              }}
              placeholder={
                azure
                  ? undefined
                  : t("settings.remoteTranscription.apiKey.placeholder")
              }
              autoComplete="off"
              variant="compact"
              disabled={isUpdating("remote_transcription_api_key")}
              className="flex-1 min-w-[280px]"
            />
          </SettingContainer>
        )}
        {enabled && (
          <SettingContainer
            title={t("settings.remoteTranscription.model.title")}
            description={t(
              azure
                ? "settings.remoteTranscription.model.descriptionAzure"
                : "settings.remoteTranscription.model.description",
            )}
            descriptionMode={descriptionMode}
            grouped={grouped}
          >
            <Input
              type="text"
              value={localModel}
              onChange={(event) => setLocalModel(event.target.value)}
              onBlur={() => {
                if (localModel !== model) {
                  updateSetting(
                    "remote_transcription_model",
                    localModel.trim(),
                  );
                }
              }}
              placeholder={azure ? "MAI-Transcribe-2.5" : "whisper-1"}
              variant="compact"
              disabled={isUpdating("remote_transcription_model")}
              className="flex-1 min-w-[280px]"
            />
          </SettingContainer>
        )}
        {enabled && (
          <SettingContainer
            title={t("settings.remoteTranscription.uploadFormat.title")}
            description={t(
              "settings.remoteTranscription.uploadFormat.description",
            )}
            descriptionMode={descriptionMode}
            grouped={grouped}
          >
            <Dropdown
              options={[
                { value: "flac", label: "FLAC (lossless)" },
                { value: "opus96", label: "Opus 96 kbps" },
                { value: "opus48", label: "Opus 48 kbps" },
                { value: "opus16", label: "Opus 16 kbps" },
              ]}
              selectedValue={uploadFormat}
              onSelect={(value) =>
                updateSetting(
                  "remote_transcription_upload_format",
                  value as RemoteUploadFormat,
                )
              }
              disabled={isUpdating("remote_transcription_upload_format")}
            />
          </SettingContainer>
        )}
        {enabled && (
          <ToggleSwitch
            checked={fallback}
            onChange={(enabled) =>
              updateSetting("remote_transcription_fallback", enabled)
            }
            isUpdating={isUpdating("remote_transcription_fallback")}
            label={t("settings.remoteTranscription.fallback.label")}
            description={t("settings.remoteTranscription.fallback.description")}
            descriptionMode={descriptionMode}
            grouped={grouped}
          />
        )}
        {enabled && fallback && (
          <Slider
            value={busyTimeoutMs}
            onChange={(value) =>
              updateSetting("remote_transcription_busy_timeout_ms", value)
            }
            min={0}
            max={10000}
            step={500}
            label={t("settings.remoteTranscription.busyTimeout.label")}
            description={t(
              "settings.remoteTranscription.busyTimeout.description",
            )}
            descriptionMode={descriptionMode}
            grouped={grouped}
            formatValue={(v) =>
              v === 0
                ? t("settings.remoteTranscription.busyTimeout.off")
                : t("settings.remoteTranscription.busyTimeout.seconds", {
                    seconds: v / 1000,
                  })
            }
          />
        )}
      </>
    );
  });

RemoteTranscription.displayName = "RemoteTranscription";
