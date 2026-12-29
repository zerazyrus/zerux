import { createFileRoute } from "@tanstack/react-router";

import { SettingsPageContainer } from "../components/settings/settingsLayout";
import { PmsIntegrationCard } from "../daily/pms/PmsIntegrationCard";

export const Route = createFileRoute("/_chat/settings/integrations")({
  component: () => (
    <SettingsPageContainer>
      <PmsIntegrationCard />
    </SettingsPageContainer>
  ),
});
