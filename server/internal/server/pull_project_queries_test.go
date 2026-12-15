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

type pullProjectTraceKey struct{}
type pullProjectTrace struct{}

func (pullProjectTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if counts, ok := ctx.Value(pullProjectTraceKey{}).(map[string]int); ok {
		if strings.Contains(query.SQL, "from orka.projects") {
			counts["projects"]++
		}
	}
	return ctx
}

func (pullProjectTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestPullQueriesProjectsRowOnce(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed pull project query test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = pullProjectTrace{}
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
	if _, err := pool.Exec(ctx, "insert into orka.projects(id,name,revision,created_by,governed,policy,policy_revision) values($1,'Pull Project Query Test',0,$2,true,$3,1)", project, owner, defaultProjectRules()); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()
	if _, err := pool.Exec(ctx, "insert into orka.members values($1,$2,'owner')", project, owner); err != nil {
		t.Fatal(err)
	}

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return owner, nil }

	counts := map[string]int{}
	tracedCtx := context.WithValue(ctx, pullProjectTraceKey{}, counts)
	req := httptest.NewRequestWithContext(tracedCtx, http.MethodGet, "/v2/sync/pull?projectId="+project+"&cursor=0&policyRevision=1&governance=1", nil)
	req.Header.Set("Authorization", "Bearer test-token")
	req.Header.Set("X-Orka-Governance", "1")
	res := httptest.NewRecorder()
	api.ServeHTTP(res, req)
	if res.Code != 200 {
		t.Fatalf("GET /v2/sync/pull failed: %d %s", res.Code, res.Body.String())
	}

	if counts["projects"] > 1 {
		t.Fatalf("queried orka.projects %d times during a single pull; expected <= 1", counts["projects"])
	}
}
