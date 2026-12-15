package server

import (
	"context"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type cleanupTraceKey struct{}
type cleanupTrace struct{}

func (cleanupTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if stats, ok := ctx.Value(cleanupTraceKey{}).(map[string]any); ok {
		lower := strings.ToLower(strings.TrimSpace(query.SQL))
		if strings.HasPrefix(lower, "select") && strings.Contains(lower, "from orka.project_blob_cleanup") {
			stats["selects"] = stats["selects"].(int) + 1
			if !strings.Contains(lower, "limit") {
				stats["unbounded"] = true
			}
		}
	}
	return ctx
}

func (cleanupTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestCleanupBlobsProcessesInBoundedBatches(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed cleanupBlobs test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = cleanupTrace{}
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()

	store := &Store{Pool: pool, Blobs: &Blobs{Root: t.TempDir()}, Resolver: &JevResolver{}}
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	const totalProjects = 150
	ids := make([]string, totalProjects)
	for i := 0; i < totalProjects; i++ {
		ids[i] = newID()
		if _, err := pool.Exec(ctx, "insert into orka.project_blob_cleanup(project_id) values($1) on conflict do nothing", ids[i]); err != nil {
			t.Fatal(err)
		}
	}
	defer func() {
		_, _ = pool.Exec(context.Background(), "delete from orka.project_blob_cleanup where project_id=any($1::uuid[])", ids)
	}()

	stats := map[string]any{"selects": 0, "unbounded": false}
	tracedCtx := context.WithValue(ctx, cleanupTraceKey{}, stats)
	store.cleanupBlobs(tracedCtx)

	var remaining int
	if err := pool.QueryRow(ctx, "select count(*) from orka.project_blob_cleanup where project_id=any($1::uuid[])", ids).Scan(&remaining); err != nil {
		t.Fatal(err)
	}
	if remaining != 0 {
		t.Fatalf("expected all %d cleanup rows to be removed, %d remain", totalProjects, remaining)
	}
	if stats["unbounded"].(bool) {
		t.Fatalf("cleanupBlobs ran an unbounded SELECT on orka.project_blob_cleanup without LIMIT")
	}
	if stats["selects"].(int) < 2 {
		t.Fatalf("expected cleanupBlobs to process %d rows across multiple bounded batches, got %d select(s)", totalProjects, stats["selects"])
	}
}
