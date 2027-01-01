import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface LearnCorrectionsProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const LearnCorrections: React.FC<LearnCorrectionsProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();
    const enabled = getSetting("learn_corrections") ?? true;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(nextEnabled) =>
          updateSetting("learn_corrections", nextEnabled)
        }
        isUpdating={isUpdating("learn_corrections")}
        label={t("settings.advanced.learnCorrections.title")}
        description={t("settings.advanced.learnCorrections.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
