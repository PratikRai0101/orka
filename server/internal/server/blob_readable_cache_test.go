package server

import (
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type blobReadTraceKey struct{}
type blobReadTrace struct{}

func (blobReadTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if counts, ok := ctx.Value(blobReadTraceKey{}).(map[string]int); ok {
		if strings.HasPrefix(query.SQL, "select p.governed,p.policy") {
			counts["project_access"]++
		}
		// pgx sends a transaction's options in its begin statement.
		if strings.HasPrefix(query.SQL, "begin") {
			counts[query.SQL]++
		}
	}
	return ctx
}

func (blobReadTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestBlobReadableDoesNotRequeryProjectAccessPerResource(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed blobReadable test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = blobReadTrace{}
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		t.Fatal(err)
	}
	defer pool.Close()

	store := &Store{Pool: pool, Blobs: &Blobs{Root: t.TempDir()}, Resolver: &JevResolver{}}
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	owner, member, project := newID(), newID(), newID()
	rules := defaultProjectRules()
	rules["memory"] = Object{"mode": "hidden", "create": "hidden", "canShare": false}
	if _, err := pool.Exec(ctx, "insert into orka.projects(id,name,revision,created_by,governed,policy,policy_revision) values($1,'Blob Readable Cache Test',1,$2,true,$3,1)", project, owner, rules); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()
	if _, err := pool.Exec(ctx, "insert into orka.members values($1,$2,'owner'),($1,$3,'member')", project, owner, member); err != nil {
		t.Fatal(err)
	}

	payload := []byte("shared blob bytes")
	hash, err := store.Blobs.Put(project, payload)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := pool.Exec(ctx, "insert into orka.blobs(project_id,hash,size) values($1,$2,$3)", project, hash, len(payload)); err != nil {
		t.Fatal(err)
	}

	const numResources = 20
	for i := 0; i < numResources; i++ {
		resID := newID()
		r := Object{
			"resourceId": resID,
			"projectId":  project,
			"revision":   i + 1,
			"kind":       "memory",
			"source":     "shared",
			"owner":      owner,
			"files":      []any{Object{"path": "note.md", "hash": hash, "size": len(payload)}},
		}
		if _, err := pool.Exec(ctx, "insert into orka.resources values($1,$2,$3,$4)", project, resID, i+1, r); err != nil {
			t.Fatal(err)
		}
	}

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return member, nil }

	counts := map[string]int{}
	tracedCtx := context.WithValue(ctx, blobReadTraceKey{}, counts)
	req := httptest.NewRequestWithContext(tracedCtx, http.MethodGet, "/v2/blobs/"+project+"/"+hash, nil)
	req.Header.Set("Authorization", "Bearer test-token")
	req.Header.Set("X-Orka-Governance", "1")
	res := httptest.NewRecorder()
	api.ServeHTTP(res, req)
	if res.Code != 404 {
		t.Fatalf("expected 404 for unreadable blob, got %d: %s", res.Code, res.Body.String())
	}

	if counts["project_access"] > 1 {
		t.Fatalf("queried projectAccess %d times for 1 blobReadable check across %d resources; expected <= 1", counts["project_access"], numResources)
	}
}
