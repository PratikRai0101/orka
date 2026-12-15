import { useCallback, useEffect, useRef, useState } from "react";
import type { InviteProject, InviteResult, Invited } from "./invite-step.js";
import { onboardingCommand } from "./use-onboarding.js";

type Scope = { user: string | null; service?: string };
interface InviteStatus {
  email: boolean;
  batch?: boolean;
  invited: Invited[];
}

export function useInvites(scope: Scope, projects: InviteProject[]) {
  const { user, service } = scope;
  const ids = projects.map(({ id }) => id).join("\n");
  const active = useRef(true);
  const first = projects.length > 1 ? projects[0].id : null;
  const choice = useRef<string | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [all, setAll] = useState(true);
  const [emailAvailable, setEmailAvailable] = useState(true);
  const [invited, setInvited] = useState<Invited[]>([]);
  const [link, setLink] = useState<string | null>(null);
  const targets = useCallback(
    (projectId: string | null) =>
      projectId ? [projectId] : ids ? ids.split("\n") : [],
    [ids],
  );
  const makeLink = useCallback(
    async (projectId: string | null) => {
      const made = await onboardingCommand<{ url: string }>(
        "invite-link",
        { projectIds: targets(projectId) },
        { user, service },
      );
      if (active.current && choice.current === projectId) setLink(made.url);
      return made.url;
    },
    [targets, user, service],
  );
  useEffect(() => {
    active.current = true;
    void onboardingCommand<InviteStatus>(
      "invites",
      { projectIds: targets(null) },
      { user, service },
    ).then(
      (status) => {
        if (!active.current || !Array.isArray(status?.invited)) return;
        const single = status.batch === false && first !== null;
        if (single && choice.current === null) {
          choice.current = first;
          setChosen(first);
        }
        setAll(!single);
        setEmailAvailable(status.email);
        setInvited(status.invited);
      },
      () => {},
    );
    return () => {
      active.current = false;
    };
  }, [targets, first, user, service]);
  useEffect(() => {
    if (!emailAvailable) void makeLink(choice.current).catch(() => {});
  }, [emailAvailable, makeLink]);
  return {
    choice: chosen,
    all,
    emailAvailable,
    invited,
    link,
    choose: (projectId: string | null) => {
      choice.current = projectId;
      setChosen(projectId);
      setLink(null);
      if (!emailAvailable) void makeLink(projectId).catch(() => {});
    },
    send: async (
      emails: string[],
      projectId: string | null,
    ): Promise<InviteResult> => {
      const result = await onboardingCommand<InviteResult>(
        "invite-send",
        { emails, projectIds: targets(projectId) },
        { user, service },
      );
      const projectIds = targets(projectId);
      if (active.current && result.sent.length)
        setInvited((before) => {
          const known = (email: string) =>
            before.find(
              (other) => other.email.toLowerCase() === email.toLowerCase(),
            );
          return [
            ...result.sent.map((email) => ({
              email,
              projectIds: [
                ...new Set([
                  ...(known(email)?.projectIds ?? []),
                  ...projectIds,
                ]),
              ],
            })),
            ...before.filter(
              (other) => !result.sent.some((email) => known(email) === other),
            ),
          ];
        });
      return result;
    },
    makeLink,
  };
}
