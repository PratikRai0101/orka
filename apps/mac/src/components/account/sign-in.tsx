import { MarkGithubIcon } from "@primer/octicons-react";
import {
  ArrowLeftIcon,
  KeyRoundIcon,
  LockIcon,
  MailIcon,
  PencilIcon,
  RefreshCwIcon,
  ServerOffIcon,
  UserPlusIcon,
  UserXIcon,
} from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type {
  OnboardingControl,
  OnboardingToastKind,
} from "../platform/onboarding-vocabulary.js";
import { invoke } from "../platform/product-command.js";
import {
  normalizeServiceUrl,
  sameServiceUrl,
} from "../projects/project-invite.js";
import {
  OnboardingButton,
  OnboardingCentred,
  OnboardingGhost,
  OnboardingShell,
  OnboardingTile,
} from "../ui/onboarding/shell.js";
import {
  OnboardingToastProvider,
  useOnboardingToast,
  useOnboardingToastKind,
} from "../ui/onboarding/toast.js";
import type { IconGlyph } from "../ui/icons.js";
import { LegalLink } from "../ui/web-link.js";
import { SignInVisual } from "./sign-in-visual.js";
import type { Account } from "./use-account.js";
import "./sign-in.css";

export type SignInProblem =
  | "keychain_denied"
  | "keychain_locked"
  | "unreachable"
  | "invalid_server"
  | "invalid_email"
  | "other";

const codeLength = 6;
const positions = [0, 1, 2, 3, 4, 5] as const;
const emailShape = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const GitHubGlyph: IconGlyph = ({ size }) => (
  <MarkGithubIcon size={Number(size) || 16} />
);

async function problemOf(error: unknown): Promise<SignInProblem> {
  try {
    return await invoke<SignInProblem>("sign_in_problem", {
      error: error instanceof Error ? error.message : String(error),
    });
  } catch {
    return "other";
  }
}

export interface SignInProps {
  account: Account;
  run: (action: () => Promise<unknown>) => Promise<void>;
  error?: string;
  invite?: { serviceUrl?: string; onCancel: () => void };
}

export function SignIn(props: SignInProps) {
  return (
    <OnboardingToastProvider
      onShow={(kind) =>
        onboardingEvents.toast("sign_in", kind as OnboardingToastKind)
      }
    >
      <SignInScreen {...props} />
    </OnboardingToastProvider>
  );
}

function Terms() {
  return (
    <p className="ob-shell__terms">
      By continuing, you agree to the{" "}
      <LegalLink
        document="terms"
        onOpen={() => onboardingEvents.control("sign_in", "terms")}
        onFail={() => onboardingEvents.toast("sign_in", "link_open")}
      >
        Terms
      </LegalLink>{" "}
      and{" "}
      <LegalLink
        document="privacy"
        onOpen={() => onboardingEvents.control("sign_in", "privacy")}
        onFail={() => onboardingEvents.toast("sign_in", "link_open")}
      >
        Privacy Policy
      </LegalLink>
      .
    </p>
  );
}

function SignInScreen({ account, run, error, invite }: SignInProps) {
  const toast = useOnboardingToast();
  const serverInvalid = useOnboardingToastKind() === "invalid_server";
  const step = useOnboardingStep("sign_in");
  const [view, setView] = useState<"entry" | "server" | "unreachable">(
    account.mode === "self-hosted" && !account.configured ? "server" : "entry",
  );
  const [keychain, setKeychain] = useState<
    "keychain_denied" | "keychain_locked" | null
  >(null);
  const [busy, setBusy] = useState(false);
  const [emailInvalid, setEmailInvalid] = useState(false);
  const [inviteDismissed, setInviteDismissed] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const methods = account.capabilities?.auth;
  const offersCode = methods?.emailCode === true;
  const offersGitHub = methods?.github === true;
  const offersPassword =
    account.mode === "self-hosted" &&
    account.capabilities?.version === 1 &&
    methods?.password === true &&
    !offersCode &&
    !offersGitHub;
  const pending = account.pending;
  const inviteElsewhere =
    !inviteDismissed &&
    invite?.serviceUrl &&
    !sameServiceUrl(invite.serviceUrl, account.url.trim())
      ? invite.serviceUrl
      : null;
  const screen = keychain
    ? keychain
    : inviteElsewhere
      ? "invite"
      : view === "unreachable"
        ? "unreachable"
        : pending === "github"
          ? "github"
          : pending === "magic-link"
            ? "code"
            : view === "server"
              ? "server"
              : methods && !offersCode && !offersGitHub && !offersPassword
                ? "no_methods"
                : "entry";

  useEffect(() => {
    if (screen !== "code") heading.current?.focus();
  }, [screen]);
  useEffect(() => {
    if (!error) return;
    let current = true;
    void problemOf(error).then((problem) => {
      if (
        current &&
        (problem === "keychain_denied" || problem === "keychain_locked")
      )
        setKeychain(problem);
    });
    return () => {
      current = false;
    };
  }, [error]);

  const connectionError =
    account.mode === "self-hosted" && view === "entry"
      ? account.connectionError
      : "";
  useEffect(() => {
    if (!connectionError) return;
    let current = true;
    void problemOf(connectionError).then((problem) => {
      if (current && problem === "unreachable") setView("unreachable");
    });
    return () => {
      current = false;
    };
  }, [connectionError]);

  const used = (control: OnboardingControl) =>
    onboardingEvents.control("sign_in", control);
  const attempt = async (
    action: () => Promise<unknown>,
    failed: (problem: SignInProblem) => void,
  ) => {
    if (busy) return;
    setBusy(true);
    toast.clear();
    try {
      await run(action);
    } catch (reason) {
      const problem = await problemOf(reason);
      if (problem === "keychain_denied" || problem === "keychain_locked")
        setKeychain(problem);
      else failed(problem);
    } finally {
      setBusy(false);
    }
  };
  const saveFailed = (retry: () => void, problem?: SignInProblem) =>
    toast.show({
      kind: "save_connection",
      message:
        problem === "unreachable"
          ? "Couldn’t reach Thencee Cloud."
          : "Couldn’t save your connection.",
      action: {
        label: "Try again",
        onClick: () => {
          used("try_again");
          retry();
        },
      },
    });
  const begin = (method: "github" | "magic-link") => {
    if (method === "magic-link" && !emailShape.test(account.email.trim())) {
      setEmailInvalid(true);
      toast.show({
        kind: "invalid_email",
        message: "Enter a valid email address",
        sticky: true,
      });
      return;
    }
    void attempt(
      () => account.begin(method),
      (problem) => {
        if (problem === "invalid_email") {
          setEmailInvalid(true);
          toast.show({
            kind: "invalid_email",
            message: "Enter a valid email address",
            sticky: true,
          });
        } else if (problem === "unreachable" && account.mode === "self-hosted")
          setView("unreachable");
        else saveFailed(() => begin(method), problem);
      },
    );
  };
  const signInWithPassword = () => {
    if (!emailShape.test(account.email.trim())) {
      setEmailInvalid(true);
      toast.show({
        kind: "invalid_email",
        message: "Enter a valid email address",
        sticky: true,
      });
      return;
    }
    if (!account.password) return;
    void attempt(
      async () => {
        await account.signIn();
        step.completed();
      },
      (problem) => {
        if (problem === "unreachable") setView("unreachable");
        else
          toast.show({
            kind: "other",
            message: "Couldn’t sign in. Check your email and password.",
            sticky: true,
          });
      },
    );
  };
  const verify = (code: string, reset: () => void) =>
    void attempt(
      async () => {
        await account.complete(null, code);
        step.completed();
      },
      (problem) => {
        reset();
        if (problem === "unreachable" && account.mode === "self-hosted")
          setView("unreachable");
        else if (problem === "unreachable")
          toast.show({
            kind: "save_connection",
            message: "Couldn’t reach Thencee Cloud.",
          });
        else
          toast.show({
            kind: "code_incorrect",
            message: "That code is wrong or expired.",
            sticky: true,
          });
      },
    );
  const connect = () => {
    try {
      normalizeServiceUrl(account.url.trim());
    } catch {
      toast.show({
        kind: "invalid_server",
        message:
          "Enter a valid address, such as https://thencee.your-team.com.",
        sticky: true,
      });
      return;
    }
    void attempt(
      async () => {
        await account.connect();
        setView("entry");
      },
      (problem) => {
        if (problem === "unreachable") setView("unreachable");
        else if (problem === "invalid_server")
          toast.show({
            kind: "invalid_server",
            message:
              "Enter a valid address, such as https://thencee.your-team.com.",
            sticky: true,
          });
        else saveFailed(connect);
      },
    );
  };
  const leave = (next: "entry" | "server", mode = account.mode) =>
    void attempt(
      async () => {
        await account.changeMode(mode);
        setKeychain(null);
        setView(next);
      },
      () => setView(next),
    );

  const shell = (
    children: React.ReactNode,
    options: { terms?: boolean } = {},
  ) => (
    <OnboardingShell
      dot={0}
      centred
      floatingToast
      frame={screen}
      headline={"Knowledge factory for\nyour agents and teams"}
      visual={<SignInVisual />}
      footer={options.terms === false ? undefined : <Terms />}
    >
      {children}
    </OnboardingShell>
  );
  const status = (text: string) => (
    <p className="ob-centred__line ob-centred__line--status">{text}</p>
  );

  if (screen === "keychain_denied" || screen === "keychain_locked")
    return shell(
      <OnboardingCentred
        mark={
          <OnboardingTile
            icon={screen === "keychain_locked" ? LockIcon : KeyRoundIcon}
          />
        }
        title={
          screen === "keychain_locked"
            ? "Unlock your keychain"
            : "Can’t access Keychain"
        }
        titleRef={heading}
        lines={status(
          screen === "keychain_locked"
            ? "Unlock your login keychain in the macOS prompt."
            : "Allow Thencee’s Keychain request to save your sign-in.",
        )}
      >
        <OnboardingButton
          variant="secondary"
          wide
          disabled={busy}
          onClick={() => {
            used("keychain_retry");
            void attempt(
              async () => {
                await account.retryKeychain();
                setKeychain(null);
              },
              () => {},
            );
          }}
        >
          Try again
        </OnboardingButton>
        <OnboardingGhost
          disabled={busy}
          onClick={() => {
            used("back");
            setKeychain(null);
            leave("entry");
          }}
        >
          <ArrowLeftIcon size={16} strokeWidth={1.75} aria-hidden="true" />
          Back to sign-in
        </OnboardingGhost>
      </OnboardingCentred>,
    );

  if (screen === "invite" && inviteElsewhere) {
    const host = new URL(inviteElsewhere).host;
    return shell(
      <OnboardingCentred
        mark={<OnboardingTile icon={UserPlusIcon} />}
        title="You’re invited to a project"
        titleRef={heading}
        lines={status(`The invite is on ${host}. Sign in there to join.`)}
      >
        <OnboardingButton
          variant="primary"
          wide
          disabled={busy}
          onClick={() => {
            used("use_invite_service");
            void attempt(
              async () => {
                await account.switchService(inviteElsewhere);
                setView("entry");
              },
              (problem) => {
                if (problem === "unreachable") setView("unreachable");
                else saveFailed(() => {});
              },
            );
          }}
        >
          Sign in to {host}
        </OnboardingButton>
        <OnboardingGhost
          disabled={busy}
          onClick={() => {
            used("join_cancel");
            setInviteDismissed(true);
            invite?.onCancel();
          }}
        >
          Dismiss invite
        </OnboardingGhost>
      </OnboardingCentred>,
    );
  }

  if (screen === "unreachable")
    return shell(
      <OnboardingCentred
        mark={<OnboardingTile icon={ServerOffIcon} />}
        title="Can’t reach your server"
        titleRef={heading}
        lines={status("Check the address and your connection.")}
      >
        <OnboardingButton
          variant="secondary"
          wide
          disabled={busy}
          onClick={() => {
            used("try_again");
            connect();
          }}
        >
          Try again
        </OnboardingButton>
        <OnboardingGhost
          disabled={busy}
          onClick={() => {
            used("server_back");
            leave("server", "self-hosted");
          }}
        >
          Edit server address
        </OnboardingGhost>
      </OnboardingCentred>,
    );

  if (screen === "no_methods")
    return shell(
      <OnboardingCentred
        mark={<OnboardingTile icon={UserXIcon} />}
        title="No way to sign in yet"
        titleRef={heading}
        centreActions
        lines={status(
          "This server has no sign-in methods turned on. Ask its admin, or change server.",
        )}
      >
        <OnboardingButton
          variant="secondary"
          className="ob-button--hug"
          disabled={busy}
          onClick={() => {
            used("connect_server");
            leave("server", "self-hosted");
          }}
        >
          Change server
        </OnboardingButton>
      </OnboardingCentred>,
    );

  if (screen === "github")
    return shell(
      <OnboardingCentred
        mark={<OnboardingTile icon={GitHubGlyph} />}
        title="Finish in your browser"
        titleRef={heading}
        lines={status("GitHub sign-in is open in your browser.")}
      >
        <OnboardingButton
          variant="secondary"
          wide
          disabled={busy}
          onClick={() => {
            used("github");
            begin("github");
          }}
        >
          <MarkGithubIcon size={16} aria-hidden="true" />
          Reopen GitHub
        </OnboardingButton>
        <OnboardingGhost
          disabled={busy}
          onClick={() => {
            used("back");
            leave("entry");
          }}
        >
          <ArrowLeftIcon size={16} strokeWidth={1.75} aria-hidden="true" />
          Back
        </OnboardingGhost>
      </OnboardingCentred>,
    );

  if (screen === "code")
    return shell(
      <OnboardingCentred
        mark={<OnboardingTile icon={MailIcon} size={20} />}
        title="Check your inbox"
        titleRef={heading}
        centreActions
        lines={status(
          `Enter the ${codeLength}-digit code sent to ${account.email.trim()}`,
        )}
      >
        <div className="signin-stack">
          <CodeBoxes
            disabled={busy}
            onInput={() => toast.clear("code_incorrect")}
            onComplete={(code, reset) => {
              used("code_entered");
              verify(code, reset);
            }}
          />
          <div className="signin-code-actions">
            <OnboardingGhost
              small
              strong
              disabled={busy}
              onClick={() => {
                used("resend_code");
                begin("magic-link");
              }}
            >
              <RefreshCwIcon size={12} strokeWidth={1.75} aria-hidden="true" />
              Resend code
            </OnboardingGhost>
            <OnboardingGhost
              small
              disabled={busy}
              onClick={() => {
                used("change_email");
                leave("entry");
              }}
            >
              <PencilIcon size={12} strokeWidth={1.75} aria-hidden="true" />
              Use a different email
            </OnboardingGhost>
          </div>
        </div>
      </OnboardingCentred>,
      { terms: false },
    );

  if (screen === "server")
    return shell(
      <OnboardingCentred title="Connect to your server" titleRef={heading}>
        <form
          className="signin-stack"
          noValidate
          onSubmit={(event) => {
            event.preventDefault();
            used("server_continue");
            connect();
          }}
        >
          <div className="signin-methods">
            <input
              className={`ob-input${serverInvalid ? " ob-input--muted" : ""}`}
              type="url"
              aria-label="Server address"
              aria-invalid={serverInvalid || undefined}
              placeholder="https://thencee.your-team.com"
              autoComplete="url"
              spellCheck={false}
              value={account.url}
              disabled={busy}
              onChange={(event) => {
                account.setUrl(event.target.value);
                toast.clear("invalid_server");
              }}
            />
            <OnboardingButton
              type="submit"
              variant="primary"
              wide
              disabled={busy}
            >
              Connect server
            </OnboardingButton>
            <OnboardingButton
              variant="secondary"
              wide
              disabled={busy}
              onClick={() => {
                used("server_back");
                leave("entry", "cloud");
              }}
            >
              Back
            </OnboardingButton>
          </div>
          <p className="signin-switch">
            Not self-hosted?
            <button
              type="button"
              className="ob-link"
              disabled={busy}
              onClick={() => {
                used("server_back");
                leave("entry", "cloud");
              }}
            >
              Sign in to Thencee Cloud
            </button>
          </p>
        </form>
      </OnboardingCentred>,
    );

  const typed = account.email.trim().length > 0 && !emailInvalid;
  return shell(
    <OnboardingCentred title="Sign in to Thencee" titleRef={heading}>
      <form
        className="signin-stack"
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          used("email_continue");
          if (offersPassword) signInWithPassword();
          else begin("magic-link");
        }}
      >
        <div className="signin-methods">
          {(!methods || offersGitHub) && (
            <OnboardingButton
              variant={typed ? "secondary" : "primary"}
              wide
              className={methods ? undefined : "ob-button--waiting"}
              disabled={busy || !methods}
              onClick={() => {
                used("github");
                begin("github");
              }}
            >
              <MarkGithubIcon size={16} aria-hidden="true" />
              Continue with GitHub
            </OnboardingButton>
          )}
          {(!methods || (offersGitHub && offersCode)) && (
            <div className="signin-or" role="presentation">
              or
            </div>
          )}
          {(!methods || offersCode || offersPassword) && (
            <>
              <input
                className="ob-input"
                type="email"
                aria-label="Email"
                aria-invalid={emailInvalid || undefined}
                placeholder="you@company.com"
                autoComplete="email"
                spellCheck={false}
                value={account.email}
                disabled={busy}
                onChange={(event) => {
                  account.setEmail(event.target.value);
                  setEmailInvalid(false);
                  toast.clear("invalid_email");
                }}
              />
              {offersPassword && (
                <input
                  className="ob-input"
                  type="password"
                  aria-label="Password"
                  placeholder="Password"
                  autoComplete="current-password"
                  value={account.password}
                  disabled={busy}
                  onChange={(event) => {
                    account.setPassword(event.target.value);
                    toast.clear("other");
                  }}
                />
              )}
              <OnboardingButton
                type="submit"
                variant={
                  typed || (methods && !offersGitHub) ? "primary" : "secondary"
                }
                wide
                disabled={busy || (offersPassword && !account.password)}
              >
                {offersPassword ? (
                  "Sign in"
                ) : (
                  <>
                    <MailIcon size={16} strokeWidth={1.75} aria-hidden="true" />
                    Continue with email
                  </>
                )}
              </OnboardingButton>
            </>
          )}
        </div>
        <p className="signin-switch">
          Self-hosted?
          <button
            type="button"
            className="ob-link"
            disabled={busy}
            onClick={() => {
              used("connect_server");
              leave("server", "self-hosted");
            }}
          >
            Connect to your server
          </button>
        </p>
      </form>
    </OnboardingCentred>,
  );
}

function CodeBoxes({
  disabled,
  onInput,
  onComplete,
}: {
  disabled: boolean;
  onInput: () => void;
  onComplete: (code: string, reset: () => void) => void;
}) {
  const [digits, setDigits] = useState<string[]>(() =>
    Array.from({ length: codeLength }, () => ""),
  );
  const boxes = useRef<(HTMLInputElement | null)[]>([]);
  const reset = () => {
    setDigits(Array.from({ length: codeLength }, () => ""));
  };
  const write = (start: number, text: string) => {
    const typed = text.replace(/\D/g, "");
    if (!typed) return;
    const next = [...digits];
    for (let offset = 0; offset < typed.length; offset++)
      if (start + offset < codeLength) next[start + offset] = typed[offset];
    setDigits(next);
    onInput();
    boxes.current[Math.min(start + typed.length, codeLength - 1)]?.focus();
    if (next.every(Boolean)) onComplete(next.join(""), reset);
  };
  useEffect(() => {
    if (!disabled) boxes.current.find((box) => !box?.value)?.focus();
  }, [disabled]);
  return (
    <div className="signin-code" role="group" aria-label="Sign-in code">
      {positions.map((index) => (
        <input
          key={index}
          ref={(node) => {
            boxes.current[index] = node;
          }}
          inputMode="numeric"
          autoComplete={index === 0 ? "one-time-code" : "off"}
          aria-label={`Digit ${index + 1} of ${codeLength}`}
          maxLength={codeLength}
          value={digits[index]}
          disabled={disabled}
          onChange={(event) => write(index, event.target.value)}
          onPaste={(event) => {
            event.preventDefault();
            write(index, event.clipboardData.getData("text"));
          }}
          onKeyDown={(event) => {
            if (event.key === "Backspace") {
              event.preventDefault();
              const target = digits[index] ? index : Math.max(index - 1, 0);
              setDigits(
                digits.map((value, at) => (at === target ? "" : value)),
              );
              onInput();
              boxes.current[target]?.focus();
            } else if (event.key === "ArrowLeft")
              boxes.current[Math.max(index - 1, 0)]?.focus();
            else if (event.key === "ArrowRight")
              boxes.current[Math.min(index + 1, codeLength - 1)]?.focus();
          }}
        />
      ))}
    </div>
  );
}
