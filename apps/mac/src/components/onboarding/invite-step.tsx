import {
  CheckIcon,
  ChevronDownIcon,
  FolderIcon,
  LinkIcon,
  LoaderIcon,
  UserIcon,
  XIcon,
} from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  countBucket,
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
  onboardingArt,
} from "../ui/onboarding/shell.js";
import { SyncPill, type SyncPillState } from "../ui/onboarding/sync-pill.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import "./invite.css";

export const LINK_COPIED_MS = 2000;
export interface InviteProject {
  id: string;
  name: string;
}
export interface Invited {
  email: string;
  projectIds: string[];
}
export type InviteProblem = "invalid" | "invited";
export interface InviteResult {
  sent: string[];
  problems: { email: string; reason: InviteProblem }[];
  failed: string[];
}
interface Chip {
  email: string;
  problem?: InviteProblem;
}
const icon = { strokeWidth: 1.75, "aria-hidden": true } as const;
const complete = /^[^\s@,]+@[^\s@,]+\.[^\s@,]{2,}$/;
const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();
const problemText = ({ email, problem }: Chip) =>
  problem === "invalid"
    ? `${email} isn’t a full email address.`
    : `${email} is already invited.`;

export function InviteVisual() {
  return (
    <div className="ob-team">
      <div className="ob-team__card">
        <div className="ob-team__head">
          <i />
          <span className="ob-team__bars">
            <i />
            <i />
          </span>
        </div>
        <div className="ob-team__rule" />
        <ul>
          {(["book-marked", "zap", "messages-square"] as const).map((name) => (
            <li key={name}>
              <span>
                <img
                  src={onboardingArt(`invite/${name}.svg`)}
                  width={14}
                  height={14}
                  alt=""
                />
              </span>
              <i />
            </li>
          ))}
        </ul>
      </div>
      <div className="ob-team__people">
        {(["maya", "sam", "lee", "kai"] as const).map((person, index) => {
          const joined = index < 2;
          return (
            <span key={person} data-pending={joined ? undefined : ""}>
              {!joined && (
                <svg viewBox="0 0 64 64" aria-hidden="true">
                  <circle
                    cx="32"
                    cy="32"
                    r="31.5"
                    fill="none"
                    stroke="currentColor"
                    strokeDasharray="4 4"
                  />
                </svg>
              )}
              <img
                src={onboardingArt(
                  `invite/user-${joined ? "joined" : "pending"}.svg`,
                )}
                width={22}
                height={22}
                alt=""
              />
              {joined && (
                <b>
                  <img
                    src={onboardingArt("invite/check-16.svg")}
                    width={16}
                    height={16}
                    alt=""
                  />
                </b>
              )}
            </span>
          );
        })}
      </div>
    </div>
  );
}

export function InviteStep({
  projects,
  singleProjectName,
  choice,
  destination,
  all,
  emailAvailable,
  invited,
  link,
  sync,
  busy,
  onChoose,
  onSend,
  onLink,
  onFinish,
  onBack,
}: {
  projects: InviteProject[];
  singleProjectName?: string;
  choice: string | null;
  destination: string;
  all: boolean;
  emailAvailable: boolean;
  invited: Invited[];
  link: string | null;
  sync: SyncPillState | null;
  busy?: boolean;
  onChoose: (projectId: string | null) => void;
  onSend: (emails: string[], projectId: string | null) => Promise<InviteResult>;
  onLink: (projectId: string | null) => Promise<string>;
  onFinish: () => void;
  onBack: () => void;
}) {
  const toast = useOnboardingToast();
  const heading = useRef<HTMLHeadingElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const area = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const picker = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const currentDestination = useRef(destination);
  const [chips, setChips] = useState<Chip[]>([]);
  const [typed, setTyped] = useState("");
  const [open, setOpen] = useState(false);
  const [sending, setSending] = useState(false);
  const [copiedDestination, setCopiedDestination] = useState<string | null>(
    null,
  );
  const [more, setMore] = useState(false);
  const step = useOnboardingStep("invite");
  useEffect(() => {
    (field.current ?? heading.current)?.focus({ preventScroll: true });
    return () => clearTimeout(timer.current);
  }, []);
  useLayoutEffect(() => {
    const node = list.current;
    setMore(Boolean(node && node.scrollHeight > node.clientHeight + 1));
  }, [invited]);
  useLayoutEffect(() => {
    const node = area.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [chips.length]);
  useLayoutEffect(() => {
    if (currentDestination.current === destination) return;
    currentDestination.current = destination;
    toast.clear("invite_send");
    toast.clear("invite_copy");
  }, [destination, toast]);
  useEffect(() => {
    if (!open) return;
    const close = (event: Event) => {
      if (
        event instanceof KeyboardEvent
          ? event.key === "Escape"
          : !picker.current?.contains(event.target as Node)
      )
        setOpen(false);
    };
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    };
  }, [open]);

  const check = (email: string, projectId: string | null): Chip => ({
    email,
    problem: !complete.test(email)
      ? "invalid"
      : invited.some(
            (other) =>
              same(other.email, email) &&
              (!projectId || other.projectIds.includes(projectId)),
          )
        ? "invited"
        : undefined,
  });
  const show = (next: Chip[]) => {
    const bad = next.find((chip) => chip.problem);
    if (!bad) return toast.clear("invite_invalid_email");
    toast.show({
      kind:
        bad.problem === "invalid"
          ? "invite_invalid_email"
          : "invite_already_invited",
      message: problemText(bad),
      sticky: true,
    });
  };
  const update = (next: Chip[]) => {
    setChips(next);
    toast.clear("invite_invalid_email");
    toast.clear("invite_already_invited");
    show(next);
  };
  const add = (text: string) => {
    const found = text
      .split(/[,;\s]+/)
      .map((part) => part.trim())
      .filter(Boolean)
      .filter(
        (email, index, all) =>
          all.findIndex((other) => same(other, email)) === index &&
          !chips.some((chip) => same(chip.email, email)),
      );
    if (found.length)
      update([...chips, ...found.map((email) => check(email, choice))]);
    setTyped("");
  };
  const ready = chips.length > 0 && chips.every((chip) => !chip.problem);
  const isCurrentDestination = () => currentDestination.current === destination;
  const send = () => {
    if (!ready || sending || !isCurrentDestination()) return;
    const emails = chips.map((chip) => chip.email);
    onboardingEvents.control("invite", "invite_send");
    onboardingEvents.choice("invite_count", countBucket(emails.length));
    setSending(true);
    toast.clear("invite_send");
    const failed = () => {
      if (!isCurrentDestination()) return;
      toast.show({
        kind: "invite_send",
        message: "Couldn’t send the invites.",
        action: { label: "Try again", onClick: send },
      });
    };
    void onSend(emails, choice)
      .then(
        (result) => {
          const kept: Chip[] = [
            ...result.problems.map(({ email, reason }) => ({
              email,
              problem: reason,
            })),
            ...result.failed.map((email) => ({ email })),
          ];
          const left = result.problems.length
            ? chips.map(
                (chip) =>
                  kept.find((other) => same(other.email, chip.email)) ?? chip,
              )
            : kept;
          setChips(left);
          show(left);
          if (result.failed.length) failed();
        },
        () => failed(),
      )
      .finally(() => setSending(false));
  };
  const copy = () => {
    if (!isCurrentDestination()) return;
    onboardingEvents.control("invite", "invite_copy_link");
    let url = link ?? "";
    void (url ? Promise.resolve(url) : onLink(choice))
      .then((made) => {
        if (!isCurrentDestination()) return;
        url = made;
        return navigator.clipboard.writeText(made);
      })
      .then(
        () => {
          if (!isCurrentDestination()) return;
          clearTimeout(timer.current);
          setCopiedDestination(destination);
          timer.current = setTimeout(
            () => setCopiedDestination(null),
            LINK_COPIED_MS,
          );
        },
        () => {
          if (!isCurrentDestination()) return;
          toast.show({
            kind: "invite_copy",
            message: url
              ? `Couldn’t copy. Select the link: ${url.replace(/^https?:\/\//, "")}`
              : "Couldn’t make the invite link.",
            ...(url ? {} : { action: { label: "Try again", onClick: copy } }),
          });
        },
      );
  };
  const choose = (id: string | null) => {
    onboardingEvents.control("invite", "invite_project", id ? "one" : "all");
    setOpen(false);
    update(chips.map((chip) => check(chip.email, id)));
    onChoose(id);
  };
  const chosen = projects.find(({ id }) => id === choice);
  const single = singleProjectName !== undefined;
  const copied = copiedDestination === destination;
  const count = chips.filter((chip) => !chip.problem).length;
  return (
    <OnboardingShell
      dot={3}
      status={<SyncPill state={sync} />}
      title="Who’s on your team?"
      titleRef={heading}
      headline={"Teammates see only\nwhat you share"}
      visual={<InviteVisual />}
      footer={
        <OnboardingFooter
          onBack={() => {
            onboardingEvents.control("invite", "back");
            onBack();
          }}
        >
          <OnboardingButton
            variant="primary"
            disabled={busy}
            onClick={() => {
              onboardingEvents.control("invite", "continue");
              step.completed();
              onFinish();
            }}
          >
            Finish setup
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <div className="ob-invite">
        <section className="ob-invite__block" aria-label="Invite teammates">
          {emailAvailable ? (
            <div
              ref={area}
              role="presentation"
              className="ob-invite__emails"
              data-sending={sending ? "" : undefined}
              onClick={() => field.current?.focus()}
            >
              {chips.map((chip) => (
                <span
                  key={chip.email}
                  className="ob-invite__chip"
                  data-problem={chip.problem}
                >
                  {chip.email}
                  <button
                    type="button"
                    aria-label={`Remove ${chip.email}`}
                    disabled={sending}
                    onClick={(event) => {
                      event.stopPropagation();
                      onboardingEvents.control("invite", "email_remove");
                      update(chips.filter((other) => other !== chip));
                      field.current?.focus();
                    }}
                  >
                    <XIcon {...icon} />
                  </button>
                </span>
              ))}
              <span className="ob-invite__field" data-value={typed}>
                <input
                  ref={field}
                  type="text"
                  inputMode="email"
                  autoCapitalize="off"
                  autoCorrect="off"
                  spellCheck={false}
                  size={1}
                  aria-label="Emails"
                  value={typed}
                  disabled={sending}
                  onChange={(event) => {
                    const value = event.target.value;
                    if (/[,;\n]/.test(value) || /\s$/.test(value)) add(value);
                    else setTyped(value);
                  }}
                  onPaste={(event) => {
                    const text = event.clipboardData.getData("text");
                    if (!/[,;\s]/.test(text.trim())) return;
                    event.preventDefault();
                    add(`${typed}${text}`);
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      if (typed.trim()) add(typed);
                      else send();
                    } else if (
                      event.key === "Backspace" &&
                      !typed &&
                      chips.length
                    )
                      update(chips.slice(0, -1));
                  }}
                  onBlur={() => typed.trim() && add(typed)}
                />
              </span>
              {!chips.length && !typed && (
                <span className="ob-invite__placeholder" aria-hidden="true">
                  Add emails, separated by commas
                </span>
              )}
            </div>
          ) : (
            <p className="ob-invite__link">
              <span>Invite link · One use · Expires in 24 hours</span>
              <span>{link ?? "Making your link…"}</span>
            </p>
          )}
          <div className="ob-invite__bar">
            <div className="ob-invite__picker" ref={picker}>
              {single ? (
                <span className="ob-invite__project" title={singleProjectName}>
                  <FolderIcon {...icon} />
                  <span>{singleProjectName}</span>
                </span>
              ) : (
                <button
                  type="button"
                  className="ob-invite__project"
                  aria-haspopup="menu"
                  aria-expanded={open}
                  aria-label={`Invite to ${chosen?.name ?? "all projects"}`}
                  disabled={sending}
                  onClick={() => setOpen((shown) => !shown)}
                >
                  <FolderIcon {...icon} />
                  <span>{chosen?.name ?? "All projects"}</span>
                  <ChevronDownIcon {...icon} />
                </button>
              )}
              {!single && open && (
                <ul className="ob-invite__menu" role="menu">
                  {[...(all ? [null] : []), ...projects].map((project) => (
                    <li key={project?.id ?? ""} role="none">
                      <button
                        type="button"
                        role="menuitemradio"
                        aria-checked={(project?.id ?? null) === choice}
                        onClick={() => choose(project?.id ?? null)}
                      >
                        <FolderIcon {...icon} />
                        <span>{project?.name ?? "All projects"}</span>
                        {(project?.id ?? null) === choice && (
                          <CheckIcon {...icon} />
                        )}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
            </div>
            <div className="ob-invite__actions">
              {copied ? (
                <span className="ob-invite__copied" role="status">
                  <img
                    src={onboardingArt("check-14.svg")}
                    width={14}
                    height={14}
                    alt=""
                  />
                  Link copied
                </span>
              ) : (
                <button
                  type="button"
                  className="ob-invite__copy"
                  disabled={sending}
                  onClick={copy}
                >
                  <LinkIcon {...icon} />
                  Copy link
                </button>
              )}
              {emailAvailable &&
                (sending ? (
                  <span className="ob-invite__sending" role="status">
                    <LoaderIcon {...icon} className="ob-spin" />
                    Sending
                  </span>
                ) : (
                  <button
                    type="button"
                    className="ob-invite__send"
                    disabled={!ready}
                    onClick={send}
                  >
                    {count > 1 ? `Send ${count} invites` : "Send invite"}
                  </button>
                ))}
            </div>
          </div>
        </section>
        {invited.length > 0 && (
          <section className="ob-invited" aria-labelledby="ob-invited-heading">
            <h2 id="ob-invited-heading">Invited</h2>
            <div className="ob-invited__frame">
              <ul ref={list}>
                {invited.map(({ email }) => (
                  <li key={email}>
                    <span className="ob-invited__who">
                      <UserIcon {...icon} />
                    </span>
                    <span className="ob-invited__email">{email}</span>
                    <span className="ob-invited__state">
                      <img
                        src={onboardingArt("check-14.svg")}
                        width={14}
                        height={14}
                        alt=""
                      />
                      Invited
                    </span>
                  </li>
                ))}
              </ul>
              {more && <i />}
            </div>
          </section>
        )}
      </div>
    </OnboardingShell>
  );
}
