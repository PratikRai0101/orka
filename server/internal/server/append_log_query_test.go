package server

import (
	"context"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type appendLogTraceKey struct{}
type appendLogTrace struct{}

func (appendLogTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if counts, ok := ctx.Value(appendLogTraceKey{}).(map[string]int); ok {
		if strings.Contains(query.SQL, "orka.env_profiles") {
			counts["env_profiles"]++
		}
	}
	return ctx
}

func (appendLogTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestAppendLogSkipsProfileQueryWhenNoUserIDs(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed appendLog test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = appendLogTrace{}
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
	if _, err := pool.Exec(ctx, "insert into orka.projects(id,name,revision,created_by) values($1,'AppendLog Test',0,$2)", project, owner); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()

	counts := map[string]int{}
	tracedCtx := context.WithValue(ctx, appendLogTraceKey{}, counts)
	if _, err := store.transaction(tracedCtx, func(q *Queries) any {
		store.appendLog(q, project, Object{"action": "system.check"}, true, nil)
		return nil
	}); err != nil {
		t.Fatal(err)
	}

	if counts["env_profiles"] != 0 {
		t.Fatalf("queried orka.env_profiles %d time(s) when event had no actor or subject; expected 0", counts["env_profiles"])
	}
}
