package server

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"testing"
)

func TestHandoffBlobsAreIsolated(t *testing.T) {
	root := t.TempDir()
	projects, handoffs := &Blobs{Root: root}, handoffBlobs{root}
	id, data := newID(), []byte("same content in both namespaces")
	projectHash, err := projects.Put(id, data)
	if err != nil {
		t.Fatal(err)
	}
	hash, err := handoffs.put(id, data)
	if err != nil || hash != projectHash {
		t.Fatalf("handoff put = %q, %v", hash, err)
	}
	if err := projects.RemoveProject(id); err != nil {
		t.Fatal(err)
	}
	if got, err := handoffs.read(id, hash); err != nil || !bytes.Equal(got, data) {
		t.Fatalf("handoff after project purge = %q, %v", got, err)
	}
	if _, err := projects.Put(id, data); err != nil {
		t.Fatal(err)
	}
	for range 2 {
		if err := handoffs.remove(id, hash); err != nil {
			t.Fatal(err)
		}
	}
	if _, err := os.Stat(filepath.Join(root, "handoffs", id)); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("handoff directory remains: %v", err)
	}
	if got, err := projects.Read(id, hash); err != nil || !bytes.Equal(got, data) {
		t.Fatalf("project after handoff removal = %q, %v", got, err)
	}
}

func TestHandoffBlobsRejectUnsafePaths(t *testing.T) {
	for _, target := range []string{"namespace symlink", "handoff directory symlink", "payload symlink", "payload directory", "corrupt payload"} {
		t.Run(target, func(t *testing.T) {
			root, outside := t.TempDir(), t.TempDir()
			b := handoffBlobs{root}
			id, data := newID(), []byte("do not remove")
			hash := bytesHash(data)
			namespace := filepath.Join(root, "handoffs")
			outsideBlob := filepath.Join(outside, id, hash)
			mkdir := func(dir string) {
				t.Helper()
				if err := os.MkdirAll(dir, 0700); err != nil {
					t.Fatal(err)
				}
			}
			symlink := func(old, new string) {
				t.Helper()
				if err := os.Symlink(old, new); err != nil {
					t.Fatal(err)
				}
			}
			mkdir(filepath.Dir(outsideBlob))
			if err := os.WriteFile(outsideBlob, data, 0600); err != nil {
				t.Fatal(err)
			}
			file := filepath.Join(namespace, id, hash)
			switch target {
			case "namespace symlink":
				symlink(outside, namespace)
			case "handoff directory symlink":
				mkdir(namespace)
				symlink(filepath.Dir(outsideBlob), filepath.Dir(file))
			case "payload symlink":
				mkdir(filepath.Dir(file))
				symlink(outsideBlob, file)
			case "payload directory":
				mkdir(file)
			case "corrupt payload":
				mkdir(filepath.Dir(file))
				if err := os.WriteFile(file, []byte("corrupt"), 0600); err != nil {
					t.Fatal(err)
				}
			}
			if _, err := b.put(id, data); err == nil {
				t.Fatal("unsafe or occupied path accepted a write")
			}
			if _, err := b.read(id, hash); err == nil {
				t.Fatal("unsafe or corrupt payload read succeeded")
			}
			if err := b.remove(id, hash); (err == nil) != (target == "corrupt payload") {
				t.Fatalf("remove = %v", err)
			}
			if got, err := os.ReadFile(outsideBlob); err != nil || !bytes.Equal(got, data) {
				t.Fatalf("unrelated file changed = %q, %v", got, err)
			}
		})
	}
}

func handoffTestStore(t *testing.T) *Store {
	t.Helper()
	url := os.Getenv("ORKA_TEST_HANDOFF_DATABASE_URL")
	if url == "" {
		t.Skip("requires a disposable PostgreSQL integration database")
	}
	store, err := Open(t.Context(), url, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(store.Pool.Close)
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	return store
}

func TestHandoffCleanupAdvancesPastFailedPagePostgres(t *testing.T) {
	s := handoffTestStore(t)
	ctx, owner := t.Context(), newID()
	idPrefix := owner[:len(owner)-4]
	data := []byte("handoff data")
	hash := bytesHash(data)
	const failedRows = handoffCleanupBatch * handoffCleanupMaxBatches
	idAt := func(i int) string { return fmt.Sprintf("%s%04d", idPrefix, i) }
	firstCleanID, lastCleanID := idAt(handoffCleanupBatch), idAt(failedRows+1)
	for i := range failedRows + 2 {
		id := idAt(i)
		_, err := s.Pool.Exec(ctx, `insert into orka.handoffs
			(id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,expires_at)
			values ($1,$2,$3,$4,'audit title','pi',0,1,0,$5,$6,'2020-01-01T00:00:00.000123Z')`,
			id, owner, newID(), bytesHash([]byte(id)), hash, len(data))
		if err != nil {
			t.Fatal(err)
		}
		if id != firstCleanID && id != lastCleanID {
			// A directory where the payload file should be causes removal to fail.
			if err := os.MkdirAll(filepath.Join(s.handoffBlobs.root, "handoffs", id, hash), 0700); err != nil {
				t.Fatal(err)
			}
		} else if _, err := s.handoffBlobs.put(id, data); err != nil {
			t.Fatal(err)
		}
	}
	cursor := s.cleanupHandoffs(ctx, handoffCleanupCursor{})
	if _, err := s.handoffBlobs.read(firstCleanID, hash); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("payload past first failed page was not cleaned: %v", err)
	}
	if _, err := s.handoffBlobs.read(lastCleanID, hash); err != nil {
		t.Fatalf("payload beyond tick limit should still be present: %v", err)
	}
	s.cleanupHandoffs(ctx, cursor)
	var pending int
	err := s.Pool.QueryRow(ctx, "select count(*) from orka.handoffs where created_by=$1 and blobs_cleaned_at is null", owner).Scan(&pending)
	if err != nil || pending != failedRows {
		t.Fatalf("pending rows = %d, %v; want %d", pending, err, failedRows)
	}
	if _, err := s.handoffBlobs.read(lastCleanID, hash); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("last payload was not cleaned on the second tick: %v", err)
	}
	// The integration suite reuses its database in later tests.
	if _, err := s.Pool.Exec(ctx, "delete from orka.handoffs where created_by=$1", owner); err != nil {
		t.Fatal(err)
	}
}

func TestHandoffCleanupPostgres(t *testing.T) {
	s := handoffTestStore(t)
	ctx, owner := t.Context(), newID()
	for _, state := range []string{"active", "expired", "revoked", "retry after deletion failure", "already missing"} {
		t.Run(state, func(t *testing.T) {
			id := newID()
			data := []byte("handoff data")
			hash := bytesHash(data)
			if state != "already missing" {
				if _, err := s.handoffBlobs.put(id, data); err != nil {
					t.Fatal(err)
				}
			}
			_, err := s.Pool.Exec(ctx, `insert into orka.handoffs
				(id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,expires_at,revoked_at)
				values ($1,$2,$3,$4,'audit title','pi',0,1,0,$5,$6,
				case when $7 then now()-interval '1 hour' else now()+interval '1 hour' end,
				case when $8 then now() end)`, id, owner, newID(), bytesHash([]byte(id)), hash, len(data),
				state == "expired" || state == "already missing", state == "revoked" || state == "retry after deletion failure")
			if err != nil {
				t.Fatal(err)
			}
			checkRow := func(cleaned bool) {
				t.Helper()
				var title string
				var marked bool
				err := s.Pool.QueryRow(ctx, "select title,blobs_cleaned_at is not null from orka.handoffs where id=$1 and created_by=$2", id, owner).Scan(&title, &marked)
				if err != nil || title != "audit title" || marked != cleaned {
					t.Fatalf("audit row = %q, %v, %v", title, marked, err)
				}
			}
			if state == "retry after deletion failure" {
				path := filepath.Join(s.handoffBlobs.root, "handoffs", id, hash)
				if err := os.Remove(path); err != nil {
					t.Fatal(err)
				}
				if err := os.Mkdir(path, 0700); err != nil {
					t.Fatal(err)
				}
				s.cleanupHandoffs(ctx, handoffCleanupCursor{})
				checkRow(false)
				if err := os.Remove(path); err != nil {
					t.Fatal(err)
				}
			}
			s.cleanupHandoffs(ctx, handoffCleanupCursor{})
			checkRow(state != "active")
			if _, err := s.handoffBlobs.read(id, hash); (state == "active" && err != nil) || (state != "active" && !errors.Is(err, fs.ErrNotExist)) {
				t.Fatalf("read after cleanup = %v", err)
			}
		})
	}
}

func TestHandoffInterruptedWritePostgres(t *testing.T) {
	s := handoffTestStore(t)
	ctx, id := t.Context(), newID()
	data := []byte("Synthetic conversation snapshot")
	hash := bytesHash(data)
	if _, err := s.Pool.Exec(ctx, "insert into orka.handoff_blob_writes(id,payload_hash,cleanup_after) values($1,$2,now())", id, hash); err != nil {
		t.Fatal(err)
	}
	writer, err := s.Pool.Begin(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer writer.Rollback(ctx)
	if _, err := writer.Exec(ctx, "delete from orka.handoff_blob_writes where id=$1", id); err != nil {
		t.Fatal(err)
	}
	if _, err := s.handoffBlobs.put(id, data); err != nil {
		t.Fatal(err)
	}
	s.cleanupHandoffs(ctx, handoffCleanupCursor{})
	if _, err := s.handoffBlobs.read(id, hash); err != nil {
		t.Fatalf("maintenance removed an in-flight write: %v", err)
	}
	// Losing the writer's connection rolls back its transaction. No active
	// handoff exists, and no compensating cleanup from the writer is needed.
	if err := writer.Rollback(ctx); err != nil {
		t.Fatal(err)
	}
	s.cleanupHandoffs(ctx, handoffCleanupCursor{})
	if _, err := s.handoffBlobs.read(id, hash); !errors.Is(err, fs.ErrNotExist) {
		t.Fatalf("abandoned bytes survived maintenance: %v", err)
	}
	var pending bool
	if err := s.Pool.QueryRow(ctx, "select exists(select 1 from orka.handoff_blob_writes where id=$1)", id).Scan(&pending); err != nil || pending {
		t.Fatalf("unexpected reservation after cleanup: pending=%v, err=%v", pending, err)
	}
}
