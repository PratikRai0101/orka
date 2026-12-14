//go:build orka_managed

package server

import "context"

type metricsTeamAdoption struct {
	InboxMessages     int64 `json:"inboxMessages"`
	InboxActiveUsers  int64 `json:"inboxActiveUsers"`
	PrivateCloudUsers int64 `json:"privateCloudUsers"`
	PrivateCloudItems int64 `json:"privateCloudItems"`
	HostedMCPUsers    int64 `json:"hostedMcpUsers"`
}

func (a *API) loadTeamAdoption(ctx context.Context, scope metricsScope) (metricsTeamAdoption, error) {
	var adoption metricsTeamAdoption
	err := a.Store.Pool.QueryRow(ctx, metricsExcludedUsersCTE+`,
		inbox_stats as (
			select count(*) as messages, count(distinct author_id) as authors
			from orka.inbox_messages
			where created_at >= (($3::date - ($4::int - 1))::timestamp at time zone 'UTC')
				and created_at < (($3::date + 1)::timestamp at time zone 'UTC')
				and not exists (select 1 from excluded where user_id = author_id)
		),
		private_stats as (
			select count(distinct owner_id) as owners, count(*) as items
			from orka.private_cloud_items
			where content is not null
				and not exists (select 1 from excluded where user_id = owner_id)
		),
		hosted_stats as (
			select count(distinct connection.user_id) as users
			from orka.hosted_mcp_connections connection
			where connection.revoked_at is null
				and connection.expires_at > $5::timestamptz
				and not exists (select 1 from excluded where user_id = connection.user_id)
		)
		select inbox.messages, inbox.authors, private.owners, private.items, hosted.users
		from inbox_stats inbox, private_stats private, hosted_stats hosted`,
		scope.excludeInternal, scope.domains, scope.today, scope.windowDays, scope.now,
	).Scan(
		&adoption.InboxMessages,
		&adoption.InboxActiveUsers,
		&adoption.PrivateCloudUsers,
		&adoption.PrivateCloudItems,
		&adoption.HostedMCPUsers,
	)
	return adoption, err
}
