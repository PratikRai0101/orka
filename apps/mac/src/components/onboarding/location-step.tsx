import { useEffect, useRef, useState } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import {
  OnboardingButton,
  OnboardingCentred,
  OnboardingShell,
} from "../ui/onboarding/shell.js";
import {
  OnboardingToastProvider,
  useOnboardingToast,
} from "../ui/onboarding/toast.js";

interface LocationStepProps {
  check: () => Promise<boolean>;
  onFound: () => void;
}

export function LocationStep(props: LocationStepProps) {
  return (
    <OnboardingToastProvider
      onShow={() => onboardingEvents.toast("location", "still_not_found")}
    >
      <Location {...props} />
    </OnboardingToastProvider>
  );
}

function Location({ check, onFound }: LocationStepProps) {
  const toast = useOnboardingToast();
  const step = useOnboardingStep("location");
  const [busy, setBusy] = useState(false);
  const [checked, setChecked] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => {
    heading.current?.focus();
  }, []);
  const again = async () => {
    onboardingEvents.control("location", "check_again");
    setBusy(true);
    const found = await check().catch(() => false);
    setBusy(false);
    if (found) {
      step.completed();
      onFound();
      return;
    }
    setChecked(true);
    toast.show({
      kind: "still_not_found",
      message: "Open the copy in Applications, then check again.",
      large: true,
      sticky: true,
    });
  };
  return (
    <OnboardingShell
      centred
      floatingToast
      frame={checked ? "location_still_not_found" : "location"}
    >
      <OnboardingCentred
        title="Move Thencee to Applications"
        titleRef={heading}
        lines={
          <p className="ob-centred__line ob-centred__line--lines">
            Quit Thencee, drag it into Applications, then reopen it.
            {checked ? "\n" : "\n​\n"}
            No access? Use ~/Applications instead.
          </p>
        }
      >
        <OnboardingButton
          variant="primary"
          wide
          disabled={busy}
          onClick={() => void again()}
        >
          Check again
        </OnboardingButton>
      </OnboardingCentred>
    </OnboardingShell>
  );
}
