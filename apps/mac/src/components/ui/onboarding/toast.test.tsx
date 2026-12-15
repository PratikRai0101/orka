// @vitest-environment jsdom
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  ONBOARDING_TOAST_MS,
  OnboardingToastProvider,
  OnboardingToastSlot,
  useOnboardingToast,
  type OnboardingToastInput,
} from "./toast.js";

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function Screen({ inputs }: { inputs: Record<string, OnboardingToastInput> }) {
  const toast = useOnboardingToast();
  return (
    <>
      {Object.entries(inputs).map(([label, input]) => (
        <button key={label} onClick={() => toast.show(input)}>
          {label}
        </button>
      ))}
      <button onClick={() => toast.clear("invalid_email")}>fixed</button>
      <OnboardingToastSlot />
    </>
  );
}

function mount(inputs: Record<string, OnboardingToastInput>) {
  const shown = vi.fn();
  render(
    <OnboardingToastProvider onShow={shown}>
      <Screen inputs={inputs} />
    </OnboardingToastProvider>,
  );
  return shown;
}

test("a second error replaces the first, and each is reported by kind", () => {
  const shown = mount({
    save: { kind: "profile_save", message: "Couldn’t save your profile." },
    send: { kind: "invite_send", message: "Couldn’t send the invites." },
  });
  fireEvent.click(screen.getByText("save"));
  fireEvent.click(screen.getByText("send"));
  expect(screen.getByRole("alert").textContent).toBe(
    "Couldn’t send the invites.",
  );
  expect(shown.mock.calls).toEqual([["profile_save"], ["invite_send"]]);
});

test("a failed action leaves after a few seconds", () => {
  mount({ save: { kind: "profile_save", message: "Couldn’t save." } });
  fireEvent.click(screen.getByText("save"));
  act(() => void vi.advanceTimersByTime(ONBOARDING_TOAST_MS - 1));
  expect(screen.getByRole("alert").textContent).toBe("Couldn’t save.");
  act(() => void vi.advanceTimersByTime(1));
  expect(screen.getByRole("alert").textContent).toBe("");
});

test("bad input stays until the input is fixed", () => {
  mount({
    email: {
      kind: "invalid_email",
      message: "Enter a full email address.",
      sticky: true,
    },
  });
  fireEvent.click(screen.getByText("email"));
  act(() => void vi.advanceTimersByTime(ONBOARDING_TOAST_MS * 4));
  expect(screen.getByRole("alert").textContent).toBe(
    "Enter a full email address.",
  );
  fireEvent.click(screen.getByText("fixed"));
  expect(screen.getByRole("alert").textContent).toBe("");
});

test("the action retries and takes the toast away", () => {
  const retry = vi.fn();
  mount({
    save: {
      kind: "profile_save",
      message: "Couldn’t save.",
      action: { label: "Try again", onClick: retry },
    },
  });
  fireEvent.click(screen.getByText("save"));
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(retry).toHaveBeenCalledTimes(1);
  expect(screen.getByRole("alert").textContent).toBe("");
});
