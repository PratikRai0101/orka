package server

import (
	"bytes"
	"context"
	"net/http"
	"net/http/httptest"
	"os"
	"strconv"
	"testing"
)

func TestBlobGetSetsContentLengthHeader(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed blob header test")
	}
	ctx := context.Background()
	store, err := Open(ctx, dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	user := newID()
	var project string
	if _, err := store.transaction(ctx, func(q *Queries) any {
		project, _ = store.createProject(q, user, "Blob Header Test", false, nil, nil, false)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	defer func() { _, _ = store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", project) }()

	api := NewAPI(store, AuthSettings{}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return user, nil }

	payload := bytes.Repeat([]byte("orka-blob-data-"), 200)
	hash := bytesHash(payload)

	putReq := httptest.NewRequest(http.MethodPut, "/v2/blobs/"+project+"/"+hash, bytes.NewReader(payload))
	putReq.Header.Set("Authorization", "Bearer test-token")
	putRes := httptest.NewRecorder()
	api.ServeHTTP(putRes, putReq)
	if putRes.Code != 200 {
		t.Fatalf("PUT blob failed: %d %s", putRes.Code, putRes.Body.String())
	}

	getReq := httptest.NewRequest(http.MethodGet, "/v2/blobs/"+project+"/"+hash, nil)
	getReq.Header.Set("Authorization", "Bearer test-token")
	getRes := httptest.NewRecorder()
	api.ServeHTTP(getRes, getReq)
	if getRes.Code != 200 {
		t.Fatalf("GET blob failed: %d %s", getRes.Code, getRes.Body.String())
	}
	if got, want := getRes.Header().Get("Content-Length"), strconv.Itoa(len(payload)); got != want {
		t.Fatalf("GET blob Content-Length = %q, want %q", got, want)
	}
}
