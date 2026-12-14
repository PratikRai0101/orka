package server

import (
	"context"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type sourcePermTraceKey struct{}
type sourcePermTrace struct{}

func (sourcePermTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if counts, ok := ctx.Value(sourcePermTraceKey{}).(map[string]int); ok {
		switch {
		case strings.HasPrefix(query.SQL, "select payload from orka.resources where project_id=$1 and id=$2"):
			counts["resource"]++
		case strings.HasPrefix(query.SQL, "select p.governed,p.policy"):
			counts["project_access"]++
		}
	}
	return ctx
}

func (sourcePermTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestSourcePermissionsDoesNotRequeryResourcesAndPolicyPerMember(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed sourcePermissions test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = sourcePermTrace{}
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()

	store := &Store{Pool: pool, Blobs: &Blobs{Root: t.TempDir()}, Resolver: &JevResolver{}}
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	owner, project := newID(), newID()
	if _, err := pool.Exec(ctx, "insert into orka.projects(id,name,revision,created_by,governed,policy,policy_revision) values($1,'Source Perm N+1 Test',5,$2,true,$3,1)", project, owner, defaultProjectRules()); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()
	if _, err := pool.Exec(ctx, "insert into orka.members values($1,$2,'owner')", project, owner); err != nil {
		t.Fatal(err)
	}
	const extraMembers = 9
	for i := 0; i < extraMembers; i++ {
		if _, err := pool.Exec(ctx, "insert into orka.members values($1,$2,'member')", project, newID()); err != nil {
			t.Fatal(err)
		}
	}

	const numRefs = 5
	refs := make([]any, numRefs)
	for i := 0; i < numRefs; i++ {
		id := newID()
		refs[i] = id
		r := Object{"resourceId": id, "projectId": project, "revision": i + 1, "kind": "memory", "source": "shared", "owner": owner}
		if _, err := pool.Exec(ctx, "insert into orka.resources values($1,$2,$3,$4)", project, id, i+1, r); err != nil {
			t.Fatal(err)
		}
	}

	counts := map[string]int{}
	tracedCtx := context.WithValue(ctx, sourcePermTraceKey{}, counts)
	newResource := Object{
		"resourceId":     newID(),
		"projectId":      project,
		"kind":           "memory",
		"source":         "shared",
		"owner":          owner,
		"contextSources": refs,
	}

	if _, err := store.transaction(tracedCtx, func(q *Queries) any {
		store.sourcePermissions(q, owner, project, newResource, nil, false)
		return nil
	}); err != nil {
		t.Fatal(err)
	}

	// With 5 refs and 10 members, each ref should be fetched at most once (<= 5)
	// and each member's projectAccess at most once (<= 10).
	if counts["resource"] > numRefs {
		t.Fatalf("queried orka.resources %d times for %d refs across %d members; expected <= %d", counts["resource"], numRefs, extraMembers+1, numRefs)
	}
	if counts["project_access"] > extraMembers+1 {
		t.Fatalf("queried projectAccess %d times for %d members; expected <= %d", counts["project_access"], extraMembers+1, extraMembers+1)
	}
}
