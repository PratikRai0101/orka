package server

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"testing"
)

type probeBlobStore struct {
	BlobStore
	onRead func()
}

func (p *probeBlobStore) Read(project, hash string) ([]byte, error) {
	p.onRead()
	return p.BlobStore.Read(project, hash)
}

func TestBlobGetDoesNotHoldDBTransactionDuringDiskRead(t *testing.T) {
	payload := []byte("blob transaction test payload")
	f := uploadTestBlob(t, payload)
	acquiredDuringRead := int32(-1)
	f.store.Blobs = &probeBlobStore{
		BlobStore: f.store.Blobs,
		onRead: func() {
			acquiredDuringRead = f.store.Pool.Stat().AcquiredConns()
		},
	}

	res := f.request(t, http.MethodGet, nil)
	if res.Code != http.StatusOK || res.Header().Get("Content-Type") != "application/octet-stream" || !bytes.Equal(res.Body.Bytes(), payload) {
		t.Fatalf("GET blob: got %d %s %q, want 200 application/octet-stream %q", res.Code, res.Header().Get("Content-Type"), res.Body.Bytes(), payload)
	}
	if acquiredDuringRead != 0 {
		t.Fatalf("DB connections acquired during disk read = %d, want 0", acquiredDuringRead)
	}
}

func TestBlobGetReturnsNotFoundWhenCleanedUpDuringRead(t *testing.T) {
	f := uploadTestBlob(t, []byte("blob removed by cleanup"))
	f.removeDuringRead(t, "delete from orka.blobs where project_id=$1 and hash=$2", f.hash)
	f.checkGetError(t, http.StatusNotFound, `{"error":"Blob not found"}`)
}

func TestBlobGetReturnsNotFoundWhenAccessIsRevokedDuringRead(t *testing.T) {
	f := uploadTestBlob(t, []byte("missing blob after access is revoked"))
	f.removeDuringRead(t, "delete from orka.members where project_id=$1 and user_id=$2", f.user)
	f.checkGetError(t, http.StatusNotFound, `{"error":"Blob not found"}`)
}

func TestBlobGetReturnsServerErrorWhenCataloguedFileIsMissing(t *testing.T) {
	f := uploadTestBlob(t, []byte("missing blob with live catalog row"))
	f.removeFile(t)
	f.checkGetError(t, http.StatusInternalServerError, `{"error":"Service unavailable"}`)
}

type blobGetFixture struct {
	store               *Store
	api                 *API
	user, project, hash string
}

func uploadTestBlob(t *testing.T, payload []byte) blobGetFixture {
	t.Helper()
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed blob GET tests")
	}
	ctx := t.Context()
	store, err := Open(ctx, dsn, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(ctx, false); err != nil {
		t.Fatal(err)
	}

	f := blobGetFixture{store: store, user: newID(), hash: bytesHash(payload)}
	if _, err := store.transaction(ctx, func(q *Queries) any {
		f.project, _ = store.createProject(q, f.user, "Blob GET test", false, nil, nil, false)
		return nil
	}); err != nil {
		t.Fatal(err)
	}
	f.api = NewAPI(store, AuthSettings{}, "")
	f.api.Authenticate = func(context.Context, string) (string, error) { return f.user, nil }
	if res := f.request(t, http.MethodPut, bytes.NewReader(payload)); res.Code != http.StatusOK {
		t.Fatalf("PUT blob: got %d %s, want 200", res.Code, res.Body)
	}
	return f
}

func (f blobGetFixture) removeDuringRead(t *testing.T, deleteSQL, key string) {
	t.Helper()
	f.store.Blobs = &probeBlobStore{
		BlobStore: f.store.Blobs,
		onRead: func() {
			// Change the database after the GET's first access check.
			tag, err := f.store.Pool.Exec(t.Context(), deleteSQL, f.project, key)
			if err != nil || tag.RowsAffected() != 1 {
				t.Fatalf("delete during blob read: got %d rows, err %v, want one row", tag.RowsAffected(), err)
			}
			f.removeFile(t)
		},
	}
}

func (f blobGetFixture) removeFile(t *testing.T) {
	t.Helper()
	if err := f.store.Blobs.Remove(f.project, f.hash); err != nil {
		t.Fatal(err)
	}
}

func (f blobGetFixture) checkGetError(t *testing.T, status int, body string) {
	t.Helper()
	if res := f.request(t, http.MethodGet, nil); res.Code != status || res.Body.String() != body {
		t.Fatalf("GET blob: got %d %s, want %d %s", res.Code, res.Body, status, body)
	}
}

func (f blobGetFixture) request(t *testing.T, method string, body io.Reader) *httptest.ResponseRecorder {
	r := httptest.NewRequestWithContext(t.Context(), method, "/v2/blobs/"+f.project+"/"+f.hash, body)
	r.Header.Set("Authorization", "Bearer test-token")
	res := httptest.NewRecorder()
	f.api.ServeHTTP(res, r)
	return res
}
