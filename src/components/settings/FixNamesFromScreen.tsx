import React from "react";
import { useTranslation } from "react-i18next";
import { ToggleSwitch } from "../ui/ToggleSwitch";
import { useSettings } from "../../hooks/useSettings";

interface FixNamesFromScreenProps {
  descriptionMode?: "inline" | "tooltip";
  grouped?: boolean;
}

export const FixNamesFromScreen: React.FC<FixNamesFromScreenProps> = React.memo(
  ({ descriptionMode = "tooltip", grouped = false }) => {
    const { t } = useTranslation();
    const { getSetting, updateSetting, isUpdating } = useSettings();
    const enabled = getSetting("fix_names_from_screen") ?? true;

    return (
      <ToggleSwitch
        checked={enabled}
        onChange={(nextEnabled) =>
          updateSetting("fix_names_from_screen", nextEnabled)
        }
        isUpdating={isUpdating("fix_names_from_screen")}
        label={t("settings.advanced.fixNamesFromScreen.title")}
        description={t("settings.advanced.fixNamesFromScreen.description")}
        descriptionMode={descriptionMode}
        grouped={grouped}
      />
    );
  },
);
