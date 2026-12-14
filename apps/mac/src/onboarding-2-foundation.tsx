import "./lib/webkit-compat.js";
import { UsersIcon } from "lucide-react";
import { useEffect } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";
import "./style.css";
import {
  OnboardingButton,
  OnboardingCentred,
  OnboardingFooter,
  OnboardingShell,
  OnboardingStepModal,
} from "./components/ui/onboarding/shell.js";
import { SyncPill } from "./components/ui/onboarding/sync-pill.js";
import {
  OnboardingToastProvider,
  useOnboardingToast,
} from "./components/ui/onboarding/toast.js";

const state = new URLSearchParams(location.search).get("state") ?? "centred";

function Toast() {
  const toast = useOnboardingToast();
  useEffect(() => {
    toast.show({
      kind: "profile_save",
      message: "Couldn’t save your profile.",
      action: { label: "Try again", onClick() {} },
      sticky: true,
    });
  }, [toast]);
  return null;
}

function Foundation() {
  if (state === "centred")
    return (
      <OnboardingShell centred>
        <OnboardingCentred
          title="Thencee couldn’t start"
          lines={
            <p className="ob-centred__line">Its local data wouldn’t open.</p>
          }
        >
          <OnboardingButton variant="primary" wide>
            Try again
          </OnboardingButton>
        </OnboardingCentred>
      </OnboardingShell>
    );
  return (
    <OnboardingToastProvider>
      <OnboardingShell
        dot={1}
        status={state === "pill" ? <SyncPill state="attention" /> : undefined}
        title="Who are you?"
        headline={"Your profile,\non every project"}
        visual={null}
        footer={
          <OnboardingFooter onBack={state === "toast" ? undefined : () => {}}>
            {state !== "toast" && (
              <OnboardingButton variant="tertiary">Skip</OnboardingButton>
            )}
            <OnboardingButton variant="primary">Choose setup</OnboardingButton>
          </OnboardingFooter>
        }
      >
        {state === "toast" && <Toast />}
        {state === "modal" && (
          <OnboardingStepModal
            icon={UsersIcon}
            title="Join Acme Web?"
            body="Maya Chen invited you to this project."
            onClose={() => {}}
          >
            <OnboardingButton variant="primary" wide>
              Join project
            </OnboardingButton>
            <OnboardingButton variant="secondary" wide>
              Not now
            </OnboardingButton>
          </OnboardingStepModal>
        )}
      </OnboardingShell>
    </OnboardingToastProvider>
  );
}

if (import.meta.env.DEV)
  createRoot(document.getElementById("root")!).render(<Foundation />);
