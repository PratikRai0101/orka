package server

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type notificationReadTraceKey struct{}
type notificationReadTrace struct{}

func (notificationReadTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if counts, ok := ctx.Value(notificationReadTraceKey{}).(map[string]int); ok {
		if strings.Contains(query.SQL, "orka.notification_reads") {
			counts["notification_reads"]++
		}
	}
	return ctx
}

func (notificationReadTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

func TestRequestRowsDoesNotQueryNotificationReadsPerRequest(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed requestRows test")
	}
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	cfg.ConnConfig.Tracer = notificationReadTrace{}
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
	if _, err := pool.Exec(ctx, "insert into orka.projects(id,name,revision,created_by,governed,policy,policy_revision) values($1,'Request Rows N+1 Test',1,$2,true,$3,1)", project, owner, defaultProjectRules()); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()
	if _, err := pool.Exec(ctx, "insert into orka.members values($1,$2,'owner')", project, owner); err != nil {
		t.Fatal(err)
	}

	const totalRequests = 20
	readIDs := map[string]bool{}
	for i := 0; i < totalRequests; i++ {
		reqID := newID()
		resID := newID()
		previewHash := fmt.Sprintf("hash-%d", i)
		payload := Object{
			"id":             reqID,
			"projectId":      project,
			"resourceId":     resID,
			"type":           "change",
			"status":         "pending",
			"author":         owner,
			"baseRevision":   0,
			"policyRevision": 1,
			"title":          fmt.Sprintf("Review %d", i),
			"previewHash":    previewHash,
			"createdAt":      fmt.Sprintf("2026-12-01T00:00:%02d.000Z", i),
		}
		content := Object{
			"resource": Object{
				"resourceId": resID,
				"projectId":  project,
				"kind":       "plan",
				"owner":      owner,
			},
		}
		if _, err := pool.Exec(ctx, "insert into orka.review_requests values($1,$2,$3,$4,$5,$6)", project, reqID, owner, previewHash, payload, content); err != nil {
			t.Fatal(err)
		}
		if i%2 == 0 {
			readIDs[reqID] = true
			if _, err := pool.Exec(ctx, "insert into orka.notification_reads values($1,$2,$3,$4)", project, owner, reqID, previewHash+":pending"); err != nil {
				t.Fatal(err)
			}
		}
	}

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return owner, nil }

	counts := map[string]int{}
	tracedCtx := context.WithValue(ctx, notificationReadTraceKey{}, counts)
	req := httptest.NewRequestWithContext(tracedCtx, http.MethodGet, "/v2/sync/pull?projectId="+project+"&cursor=0&policyRevision=1&governance=1", nil)
	req.Header.Set("Authorization", "Bearer test-token")
	req.Header.Set("X-Orka-Governance", "1")
	res := httptest.NewRecorder()
	api.ServeHTTP(res, req)
	if res.Code != 200 {
		t.Fatalf("GET /v2/sync/pull failed: %d %s", res.Code, res.Body.String())
	}

	var body struct {
		Requests []Object `json:"requests"`
	}
	if err := json.Unmarshal(res.Body.Bytes(), &body); err != nil {
		t.Fatal(err)
	}
	if len(body.Requests) != totalRequests {
		t.Fatalf("got %d requests, want %d", len(body.Requests), totalRequests)
	}
	for _, r := range body.Requests {
		id := text(r["id"])
		wantUnread := !readIDs[id]
		if flag(r["unread"]) != wantUnread {
			t.Fatalf("request %s unread = %v, want %v", id, r["unread"], wantUnread)
		}
	}
	if counts["notification_reads"] > 1 {
		t.Fatalf("queried orka.notification_reads %d times for %d review requests; expected <= 1", counts["notification_reads"], totalRequests)
	}
}
