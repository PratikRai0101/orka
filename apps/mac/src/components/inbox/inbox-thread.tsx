import {
  useEffect,
  useId,
  useRef,
  useState,
  type FormEvent,
  type ReactNode,
} from "react";
import { createRequestId } from "../../lib/request-id.js";
import { CollectionSkeleton } from "../library/collection-skeleton.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { Textarea } from "../ui/textarea.js";
import { useToasts } from "../ui/toasts.js";
import { UpdatedTime } from "../ui/updated-time.js";
import { InboxAgentIcon, InboxDestinationIcon } from "./inbox-icons.js";
import {
  inboxAccessLost,
  useReplyToInboxMessage,
  type InboxAccount,
  type useInboxReplies,
} from "./use-inbox.js";

const REPLY_LIMIT = 8000;

function inboxAgentBrand(source: string) {
  switch (source) {
    case "claude":
      return { name: "Claude", icon: "claude.svg" };
    case "codex":
      return { name: "Codex", icon: "codex.svg" };
    case "cursor":
      return { name: "Cursor", icon: "cursor.svg" };
    case "grok":
      return { name: "Grok Bot", icon: "grok.jpg" };
    default:
      return undefined;
  }
}

export function inboxSenderName(account: string, sourceAgent?: string) {
  return sourceAgent
    ? (inboxAgentBrand(sourceAgent)?.name ?? sourceAgent)
    : account;
}

export function InboxSourceMark({
  sourceAgent,
  fallback = null,
}: {
  sourceAgent?: string;
  fallback?: ReactNode;
}) {
  if (!sourceAgent) return fallback;
  const brand = inboxAgentBrand(sourceAgent);
  if (!brand) {
    return (
      <span
        className="inbox-source-mark"
        role="img"
        aria-label={sourceAgent}
        title={sourceAgent}
      >
        <Icon icon={InboxAgentIcon} size="sm" />
      </span>
    );
  }
  return (
    <img
      className="inbox-source-mark"
      src={`${import.meta.env.BASE_URL}source-icons/${brand.icon}`}
      width={16}
      height={16}
      alt={brand.name}
      title={brand.name}
      draggable={false}
    />
  );
}

export function InboxAvatar({
  name,
  sourceAgent,
}: {
  name: string;
  sourceAgent?: string;
}) {
  const words = name.trim().split(/\s+/);
  const first = Array.from(words[0] ?? "")[0] ?? "?";
  const last =
    words.length > 1
      ? (Array.from(words[words.length - 1] ?? "")[0] ?? "")
      : "";
  return (
    <span className="inbox-avatar">
      <InboxSourceMark
        sourceAgent={sourceAgent}
        fallback={
          <span aria-hidden="true">{(first + last).toLocaleUpperCase()}</span>
        }
      />
    </span>
  );
}

export function InboxSender({
  name,
  author,
  sourceAgent,
  sourceAgentFromConnection,
}: {
  name: string;
  author?: string | null;
  sourceAgent?: string;
  sourceAgentFromConnection?: boolean;
}) {
  if (sourceAgent) {
    return (
      <>
        <strong>
          <bdi>{inboxSenderName(name, sourceAgent)}</bdi>
        </strong>
        <span>
          {sourceAgentFromConnection ? "Via" : "Reported via"} <bdi>{name}</bdi>
        </span>
        {author && (
          <span>
            By <bdi>{author}</bdi>
          </span>
        )}
      </>
    );
  }
  return (
    <>
      <strong>
        {author && "By "}
        <bdi>{author || name}</bdi>
      </strong>
      {author && (
        <span>
          Sent by <bdi>{name}</bdi>
        </span>
      )}
    </>
  );
}

export function InboxReplyComposer({
  account,
  messageId,
  disabled,
}: {
  account: InboxAccount;
  messageId: string;
  disabled: boolean;
}) {
  const [draft, setDraft] = useState("");
  const [validation, setValidation] = useState<string>();
  const input = useRef<HTMLTextAreaElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const attempted = useRef<{ body: string; id: string } | null>(null);
  const submitting = useRef(false);
  const reply = useReplyToInboxMessage(account, messageId);
  const { notify } = useToasts();
  const body = draft.trim();
  const locked = disabled || reply.isPending;
  const sendError = reply.isError
    ? inboxAccessLost(reply.error)
      ? "This thread is no longer available."
      : "Couldn’t confirm your reply. Try sending it again."
    : undefined;

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (!body || locked || submitting.current) return;
    if (Array.from(body).length > REPLY_LIMIT) {
      setValidation("Use at most 8,000 characters.");
      input.current?.focus();
      return;
    }
    if (attempted.current?.body !== body)
      attempted.current = { body, id: createRequestId() };
    submitting.current = true;
    try {
      await reply.mutateAsync(attempted.current);
      attempted.current = null;
      setDraft("");
      if (
        document.activeElement === document.body ||
        form.current?.contains(document.activeElement)
      ) {
        input.current?.focus();
      }
      notify({ title: "Reply sent" });
    } catch {
      // Keep the draft and reuse the same request ID when delivery is uncertain.
    } finally {
      submitting.current = false;
    }
  };

  return (
    <form
      ref={form}
      className="inbox-reply-form"
      onSubmit={(event) => void submit(event)}
    >
      <Textarea
        ref={input}
        aria-label="Write a reply"
        placeholder="Write a reply…"
        value={draft}
        rows={2}
        size="sm"
        readOnly={locked}
        error={validation ?? sendError}
        onChange={(event) => {
          setDraft(event.target.value);
          if (validation) setValidation(undefined);
          if (reply.isError) reply.reset();
        }}
      />
      <Button
        size="sm"
        variant="primary"
        type="submit"
        disabled={!body || locked}
      >
        {reply.isPending ? "Sending…" : "Send reply"}
      </Button>
    </form>
  );
}

export function InboxThread({
  replyCount,
  replies,
}: {
  replyCount: number;
  replies: ReturnType<typeof useInboxReplies>;
}) {
  const listId = useId();
  const [showEarlier, setShowEarlier] = useState(false);
  const older = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const restoreOlderFocus = useRef(false);
  useEffect(() => {
    if (replies.isFetchingNextPage || !restoreOlderFocus.current) return;
    restoreOlderFocus.current = false;
    if (document.activeElement === document.body)
      (older.current ?? list.current)?.focus({ preventScroll: true });
  }, [replies.isFetchingNextPage, replies.data, replies.error]);
  const entries = Array.from(
    new Map(
      replies.data?.pages.flatMap(({ items }) =>
        items.map((item) => [item.id, item] as const),
      ),
    ).values(),
  ).reverse();
  const count = Math.max(replyCount, entries.length);
  const participants = [
    ...new Map(
      [...entries]
        .reverse()
        .map((reply) => [
          JSON.stringify([reply.authorName, reply.sourceAgent]),
          reply,
        ]),
    ),
  ].slice(0, 3);
  const hiddenCount = Math.max(count - 2, 0);
  const incompleteCount = replies.hasNextPage && replyCount <= entries.length;
  const earlierLabel = incompleteCount
    ? "Show earlier replies"
    : `Show ${hiddenCount} earlier ${hiddenCount === 1 ? "reply" : "replies"}`;
  const visible = showEarlier ? entries : entries.slice(-2);
  const now = new Date();

  return (
    <section className="inbox-thread" aria-label="Replies">
      <div className="inbox-thread-summary">
        {participants.length > 0 && (
          <div className="inbox-thread-people" aria-hidden="true">
            {participants.map(([key, reply]) => (
              <InboxAvatar
                name={reply.authorName}
                sourceAgent={reply.sourceAgent}
                key={key}
              />
            ))}
          </div>
        )}
        <h3>
          {count === 0 || incompleteCount
            ? "Replies"
            : count === 1
              ? "1 reply"
              : `${count} replies`}
        </h3>
        {replies.data && (hiddenCount > 0 || replies.hasNextPage) && (
          <Button
            size="sm"
            variant="tertiary"
            className="inbox-thread-disclosure"
            aria-expanded={showEarlier}
            aria-controls={listId}
            onClick={() => {
              setShowEarlier(!showEarlier);
              if (
                !showEarlier &&
                entries.length <= 2 &&
                replies.hasNextPage &&
                !replies.isFetching
              )
                void replies.fetchNextPage();
            }}
          >
            {showEarlier ? "Hide earlier replies" : earlierLabel}
            <Icon icon={InboxDestinationIcon} size="xs" />
          </Button>
        )}
      </div>
      {replies.isPending && (
        <LoadingRegion
          id={`${listId}-loading`}
          label="Loading replies"
          loading
          skeleton={<CollectionSkeleton />}
        >
          <div />
        </LoadingRegion>
      )}
      {replies.isError && (
        <p className="inbox-action-error" role="alert">
          Couldn’t load replies.
        </p>
      )}
      {!replies.isFetchingNextPage &&
        replies.isError &&
        !replies.isFetchNextPageError && (
          <Button
            size="sm"
            type="button"
            onClick={() => void replies.refetch()}
          >
            Try again
          </Button>
        )}
      {showEarlier && replies.hasNextPage && (
        <Button
          ref={older}
          size="sm"
          disabled={replies.isFetching}
          onClick={() => {
            restoreOlderFocus.current =
              document.activeElement === older.current;
            void replies.fetchNextPage();
          }}
        >
          {replies.isFetchingNextPage
            ? "Loading older replies…"
            : replies.isFetchNextPageError
              ? "Retry loading older replies"
              : "Load older replies"}
        </Button>
      )}
      {visible.length > 0 && (
        <ol
          id={listId}
          ref={list}
          className="inbox-replies"
          aria-label="Replies"
          tabIndex={-1}
        >
          {visible.map((reply) => (
            <li className="inbox-thread-entry" key={reply.id}>
              <div className="inbox-thread-reply">
                <InboxAvatar
                  name={reply.authorName}
                  sourceAgent={reply.sourceAgent}
                />
                <div className="inbox-message-content">
                  <p className="inbox-reader-meta">
                    <InboxSender
                      name={reply.authorName}
                      sourceAgent={reply.sourceAgent}
                      sourceAgentFromConnection={
                        reply.sourceAgentFromConnection
                      }
                    />
                    <UpdatedTime
                      value={reply.createdAt}
                      now={now}
                      label="Sent"
                    />
                  </p>
                  <p className="inbox-reply-body">{reply.body}</p>
                </div>
              </div>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}
