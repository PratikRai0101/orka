import { useEffect, useId, useRef, useState } from "react";
import {
  useFluidHover,
  useRegisterFluidHoverItem,
} from "../../hooks/use-fluid-hover.js";
import { CollectionSkeleton } from "../library/collection-skeleton.js";
import { Button } from "../ui/button.js";
import { EmptyState } from "../ui/empty-state.js";
import { FluidHoverHighlight } from "../ui/fluid-hover-highlight.js";
import { Icon } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import { LoadingRegion } from "../ui/loading-region.js";
import {
  SegmentedControl,
  type SegmentedOption,
} from "../ui/segmented-control.js";
import { useToasts } from "../ui/toasts.js";
import { UpdatedTime } from "../ui/updated-time.js";
import { InboxAgentMenu } from "./inbox-agent-menu.js";
import { InboxComposer } from "./inbox-composer.js";
import {
  InboxAvatar,
  InboxReplyComposer,
  InboxSender,
  inboxSenderName,
  InboxSourceMark,
  InboxThread,
} from "./inbox-thread.js";
import {
  InboxCloseIcon,
  InboxComposeIcon,
  InboxPrivateIcon,
  InboxRefreshIcon,
  InboxTeamIcon,
  InboxTrayIcon,
} from "./inbox-icons.js";
import {
  inboxAccessLost,
  inboxFailure,
  useInbox,
  useInboxMessage,
  useInboxReplies,
  useRefreshInbox,
  useUpdateInboxMessage,
  type InboxAccount,
  type InboxAction,
  type InboxFilter,
  type InboxMessage,
  type InboxStatus,
} from "./use-inbox.js";
import "./inbox.css";

const filterOptions: SegmentedOption<InboxFilter>[] = [
  { value: "all", label: "All" },
  { value: "open", label: "Open" },
  { value: "claimed", label: "Assigned" },
  { value: "done", label: "Done" },
];
const statusLabel: Record<InboxStatus, string> = {
  open: "Open",
  claimed: "Assigned",
  done: "Done",
};

function MessageScope({
  message,
  compact,
}: {
  message: InboxMessage;
  compact?: boolean;
}) {
  const label = message.projectId
    ? `${compact ? "Team" : "Team Cloud"} · ${message.projectName ?? "Project"}`
    : "Private Cloud";
  return (
    <span
      className="inbox-scope"
      title={label}
      data-scope={message.projectId ? "team" : "private"}
    >
      <Icon
        icon={message.projectId ? InboxTeamIcon : InboxPrivateIcon}
        size="xs"
      />
      <span>{label}</span>
    </span>
  );
}

function InboxMessageRow({
  message,
  index,
  register,
  selected,
  onRead,
}: {
  message: InboxMessage;
  index: number;
  register: ReturnType<typeof useFluidHover>["registerItem"];
  selected: boolean;
  onRead: (id: string) => void;
}) {
  const ref = useRef<HTMLButtonElement>(null);
  useRegisterFluidHoverItem(register, index, ref);
  const sender = inboxSenderName(message.authorName, message.sourceAgent);
  return (
    <li>
      <button
        ref={ref}
        id={`inbox-message-${message.id}`}
        type="button"
        className="inbox-row"
        aria-current={selected || undefined}
        onClick={() => onRead(message.id)}
      >
        <span className="inbox-row-content">
          <span className="inbox-row-heading">
            <InboxSourceMark sourceAgent={message.sourceAgent} />
            <span className="inbox-row-title" title={message.title}>
              {message.title}
            </span>
          </span>
          <MessageScope message={message} compact />
        </span>
        <span className="inbox-row-status" data-status={message.status}>
          {statusLabel[message.status]}
        </span>
        {message.assignedAgentName && (
          <span className="inbox-row-attribution">
            <span>
              Sent by <bdi>{sender}</bdi>
            </span>
            <span>
              Assigned to <bdi>{message.assignedAgentName}</bdi>
            </span>
          </span>
        )}
      </button>
    </li>
  );
}

function InboxList({
  messages,
  selectedId,
  onRead,
}: {
  messages: InboxMessage[];
  selectedId: string | null;
  onRead: (id: string) => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const hover = useFluidHover(ref, { axis: "y" });
  return (
    <div className="inbox-list" ref={ref} {...hover.handlers}>
      <FluidHoverHighlight hover={hover} className="inbox-highlight" />
      <ul aria-label="Inbox messages">
        {messages.map((message, index) => (
          <InboxMessageRow
            key={message.id}
            message={message}
            index={index}
            register={hover.registerItem}
            selected={selectedId === message.id}
            onRead={onRead}
          />
        ))}
      </ul>
    </div>
  );
}

function InboxLoading({ title, id }: { title: string; id: string }) {
  return (
    <LoadingRegion
      id={id}
      label={title}
      loading
      skeleton={<CollectionSkeleton />}
    >
      <div />
    </LoadingRegion>
  );
}

function MessageReader({
  account,
  id,
  onBack,
}: {
  account: InboxAccount;
  id: string;
  onBack: () => void;
}) {
  const messageQuery = useInboxMessage(account, id);
  const mutation = useUpdateInboxMessage(account, id);
  const message = messageQuery.data;
  const rootUnavailable = inboxAccessLost(messageQuery.error);
  const threadsSupported = message?.replyCount !== undefined;
  const replies = useInboxReplies(
    account,
    id,
    threadsSupported && !rootUnavailable,
  );
  const gone =
    rootUnavailable || (threadsSupported && inboxAccessLost(replies.error));
  const pending = messageQuery.isFetching && !messageQuery.isFetchedAfterMount;
  const subject = useId();
  const back = useRef<HTMLButtonElement>(null);
  const actions = useRef<HTMLDivElement>(null);
  const status = useRef<HTMLSpanElement>(null);
  const restoreActionFocus = useRef(false);
  useEffect(() => back.current?.focus(), []);
  useEffect(() => {
    if (!restoreActionFocus.current || mutation.isPending) return;
    restoreActionFocus.current = false;
    if (document.activeElement !== document.body) return;
    (actions.current?.querySelector("button") ?? status.current)?.focus();
  }, [mutation.isPending]);
  const change = (input: InboxAction) => {
    if (!message || mutation.isPending) return;
    if (input.action === "assign") status.current?.focus();
    restoreActionFocus.current = Boolean(
      actions.current?.contains(document.activeElement),
    );
    mutation.mutate({ ...input, expectedRevision: message.revision });
  };
  const assignableAgents = message?.assignableAgents ?? [];
  const agentUnavailable =
    mutation.variables?.action === "assign" &&
    inboxFailure(mutation.error, "unavailable");
  return (
    <section className="inbox-reader-pane" aria-label="Reading pane">
      <IconButton
        className="inbox-reader-close"
        ref={back}
        icon={InboxCloseIcon}
        size="sm"
        variant="tertiary"
        aria-label="Back to Inbox"
        title="Back to Inbox"
        onClick={onBack}
      />
      <div
        className="inbox-reader-scroll"
        role="region"
        aria-label="Message and replies"
        tabIndex={0}
      >
        {pending ? (
          <InboxLoading title="Loading message" id="inbox-message" />
        ) : gone || !message ? (
          <EmptyState
            title={gone ? "Message unavailable" : "Couldn’t load message"}
            description={
              gone ? "It may no longer be shared with you." : undefined
            }
            announce
            actions={
              !gone && (
                <Button size="sm" onClick={() => void messageQuery.refetch()}>
                  Try again
                </Button>
              )
            }
          />
        ) : (
          <article className="inbox-reader" aria-labelledby={subject}>
            <header className="inbox-reader-header">
              <div className="inbox-reader-scope">
                <MessageScope message={message} />
              </div>
              <div className="inbox-reader-subject">
                <h2 id={subject}>{message.title}</h2>
                <div ref={actions} className="inbox-reader-actions">
                  <span
                    ref={status}
                    className="inbox-row-status"
                    data-status={message.status}
                    role="status"
                    tabIndex={-1}
                  >
                    {statusLabel[message.status]}
                  </span>
                  {message.status === "open" && (
                    <Button
                      size="sm"
                      disabled={mutation.isPending}
                      onClick={() => change({ action: "claim" })}
                    >
                      Assign to me
                    </Button>
                  )}
                  {message.status === "open" && assignableAgents.length > 0 && (
                    <InboxAgentMenu
                      agents={assignableAgents}
                      disabled={mutation.isPending}
                      onAssign={(agentConnectionId) =>
                        change({ action: "assign", agentConnectionId })
                      }
                    />
                  )}
                  {message.status === "claimed" && message.claimedByYou && (
                    <>
                      <Button
                        size="sm"
                        disabled={mutation.isPending}
                        onClick={() => change({ action: "release" })}
                      >
                        Unassign
                      </Button>
                      <Button
                        size="sm"
                        disabled={mutation.isPending}
                        onClick={() => change({ action: "complete" })}
                      >
                        Mark complete
                      </Button>
                    </>
                  )}
                </div>
              </div>
              {mutation.isError && (
                <p className="inbox-action-error" role="alert">
                  {inboxFailure(mutation.error, "conflict")
                    ? "This message changed. The latest status is shown above."
                    : agentUnavailable
                      ? "That agent is no longer available."
                      : "Couldn’t update the message. Try again."}
                </p>
              )}
            </header>
            <div className="inbox-post">
              <InboxAvatar
                name={message.author || message.authorName}
                sourceAgent={message.sourceAgent}
              />
              <div className="inbox-message-content">
                <p className="inbox-reader-meta">
                  <InboxSender
                    name={message.authorName}
                    author={message.author}
                    sourceAgent={message.sourceAgent}
                    sourceAgentFromConnection={
                      message.sourceAgentFromConnection
                    }
                  />
                  <UpdatedTime
                    value={message.createdAt}
                    now={new Date()}
                    label="Sent"
                  />
                  {message.assignedAgentName ? (
                    <span>
                      Assigned to <bdi>{message.assignedAgentName}</bdi>
                    </span>
                  ) : (
                    message.status === "claimed" && (
                      <span>
                        {message.claimedByYou
                          ? "Assigned to you"
                          : `Assigned to ${message.claimedByName ?? "a team member"}`}
                      </span>
                    )
                  )}
                </p>
                <p className="inbox-reader-body">{message.body}</p>
                {message.metadata &&
                  Object.keys(message.metadata).length > 0 && (
                    <details className="inbox-details">
                      <summary>Metadata</summary>
                      <pre className="inbox-metadata-json">
                        {JSON.stringify(message.metadata, null, 2)}
                      </pre>
                    </details>
                  )}
              </div>
            </div>
            {threadsSupported && (
              <InboxThread
                replyCount={message.replyCount ?? 0}
                replies={replies}
              />
            )}
          </article>
        )}
      </div>
      {!pending && !gone && threadsSupported && message && (
        <InboxReplyComposer
          account={account}
          messageId={message.id}
          disabled={!replies.data}
        />
      )}
    </section>
  );
}

export function Inbox({ account }: { account: InboxAccount }) {
  const [filter, setFilter] = useState<InboxFilter>("all");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [composing, setComposing] = useState(false);
  const returnTo = useRef<string | null>(null);
  const refresh = useRef<HTMLButtonElement>(null);
  const refreshInbox = useRefreshInbox();
  const query = useInbox(account, filter);
  const destinations = query.data?.pages[0];
  // A message can reappear at a pagination boundary when the status filter changes.
  const messages = Array.from(
    new Map(
      query.data?.pages.flatMap((page) =>
        page.items.map((item) => [item.id, item] as const),
      ),
    ).values(),
  );
  const { notify } = useToasts();
  const pending = query.isFetching && !query.isFetchedAfterMount;
  const unavailable = inboxFailure(query.error, "unsupported");
  const accessLost = inboxAccessLost(query.error);
  useEffect(() => {
    if (!selectedId && returnTo.current) {
      const previous = document.getElementById(
        `inbox-message-${returnTo.current}`,
      );
      (previous ?? refresh.current)?.focus();
      returnTo.current = null;
    }
  }, [selectedId]);
  return (
    <div className="inbox-content">
      <div className="inbox-toolbar">
        <SegmentedControl
          label="Message status"
          className="inbox-status-filter"
          value={filter}
          options={filterOptions}
          onChange={(next) => {
            if (next === filter) return;
            returnTo.current = null;
            setSelectedId(null);
            setFilter(next);
          }}
          disabled={unavailable || accessLost}
        />
        <div className="inbox-toolbar-actions">
          <IconButton
            ref={refresh}
            icon={InboxRefreshIcon}
            size="sm"
            aria-label="Refresh Inbox"
            title="Refresh Inbox"
            disabled={query.isFetching || accessLost}
            onClick={refreshInbox}
          />
          <Button
            variant="primary"
            size="sm"
            disabled={
              pending ||
              query.isError ||
              !destinations ||
              !(destinations.privateAvailable || destinations.projects.length)
            }
            onClick={() => setComposing(true)}
          >
            <Icon icon={InboxComposeIcon} /> New message
          </Button>
        </div>
      </div>
      <div className="inbox-workspace">
        <div className="inbox-list-pane">
          {pending ? (
            <InboxLoading title="Loading Inbox" id="inbox-list" />
          ) : query.isError &&
            (!messages.length || unavailable || accessLost) ? (
            <EmptyState
              title={
                unavailable
                  ? "Inbox unavailable on this service"
                  : "Couldn’t load Inbox"
              }
              description={
                unavailable
                  ? "Update your Orka service to use Inbox."
                  : undefined
              }
              announce
              actions={
                !accessLost &&
                !unavailable && (
                  <Button size="sm" onClick={() => void query.refetch()}>
                    Try again
                  </Button>
                )
              }
            />
          ) : messages.length === 0 ? (
            <EmptyState
              icon={InboxTrayIcon}
              title={
                filter === "all"
                  ? "No messages yet"
                  : `No ${statusLabel[filter].toLowerCase()} messages`
              }
              description={
                filter === "all"
                  ? "Send a message to leave a handoff for yourself or your team."
                  : undefined
              }
              announce
            />
          ) : (
            <>
              {query.isRefetchError && (
                <p role="alert" className="inbox-action-error">
                  Couldn’t refresh Inbox. Try again.
                </p>
              )}
              <InboxList
                messages={messages}
                selectedId={selectedId}
                onRead={(id) => {
                  returnTo.current = id;
                  setSelectedId(id);
                }}
              />
              {query.hasNextPage && (
                <Button
                  size="sm"
                  disabled={query.isFetching}
                  onClick={() => void query.fetchNextPage()}
                >
                  {query.isFetchingNextPage
                    ? "Loading…"
                    : query.isFetchNextPageError
                      ? "Retry loading messages"
                      : "Load more"}
                </Button>
              )}
            </>
          )}
        </div>
        {selectedId && !accessLost ? (
          <MessageReader
            key={selectedId}
            account={account}
            id={selectedId}
            onBack={() => setSelectedId(null)}
          />
        ) : messages.length > 0 && !accessLost ? (
          <section className="inbox-reader-pane" aria-label="Reading pane">
            <EmptyState title="Select a message" />
          </section>
        ) : null}
      </div>
      {composing && destinations && !accessLost && (
        <InboxComposer
          account={account}
          destinations={destinations}
          onClose={() => setComposing(false)}
          onSent={() => {
            setComposing(false);
            setFilter("all");
            notify({ title: "Message sent" });
          }}
        />
      )}
    </div>
  );
}
