package server

import (
	"context"
	"errors"
	"io"
	"net/http"
	"os"
	"path/filepath"
)

type Blobs struct{ Root string }
type BlobStore interface {
	Read(string, string) ([]byte, error)
	Put(string, []byte) (string, error)
	RemoveProject(string) error
	Remove(string, string) error
}

func (b *Blobs) path(project, hash string) (string, error) {
	if !validUUID(project) || !validDigest(hash) {
		return "", bad("Invalid blob identity")
	}
	return filepath.Join(b.Root, project, hash), nil
}
func (b *Blobs) Read(project, hash string) ([]byte, error) {
	path, err := b.path(project, hash)
	if err != nil {
		return nil, err
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	if bytesHash(data) != hash {
		return nil, errors.New("blob integrity failure")
	}
	return data, nil
}
func (b *Blobs) Put(project string, data []byte) (string, error) {
	hash := bytesHash(data)
	path, err := b.path(project, hash)
	if err != nil {
		return "", err
	}
	if err = os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return "", err
	}
	f, err := os.CreateTemp(filepath.Dir(path), ".staged-")
	if err != nil {
		return "", err
	}
	defer os.Remove(f.Name())
	if _, err = f.Write(data); err == nil {
		err = f.Sync()
	}
	closeErr := f.Close()
	if err != nil {
		return "", err
	}
	if closeErr != nil {
		return "", closeErr
	}
	if err = os.Rename(f.Name(), path); err != nil {
		return "", err
	}
	dir, err := os.Open(filepath.Dir(path))
	if err != nil {
		return "", err
	}
	defer dir.Close()
	if err = dir.Sync(); err != nil {
		return "", err
	}
	return hash, nil
}
func (b *Blobs) Remove(project, hash string) error {
	path, err := b.path(project, hash)
	if err != nil {
		return err
	}
	parent, err := os.Lstat(filepath.Dir(path))
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return err
	}
	if !parent.IsDir() {
		return errors.New("blob cleanup requires a project directory, not a symlink")
	}
	info, err := os.Lstat(path)
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return err
	}
	if !info.Mode().IsRegular() {
		return errors.New("blob cleanup requires a regular file")
	}
	if err = os.Remove(path); err != nil {
		return err
	}
	dir, err := os.Open(filepath.Dir(path))
	if err != nil {
		return err
	}
	defer dir.Close()
	return dir.Sync()
}
func (b *Blobs) RemoveProject(project string) error {
	if !validUUID(project) {
		return bad("Invalid project identity")
	}
	return os.RemoveAll(filepath.Join(b.Root, project))
}

const handoffBlobDirectory = "handoffs"

type handoffBlobs struct{ root string }

func openBlobDirectory(parent *os.Root, name string) (*os.Root, error) {
	info, err := parent.Lstat(name)
	if err != nil {
		return nil, err
	}
	if !info.IsDir() {
		return nil, errors.New("blob storage requires a directory, not a symlink")
	}
	return parent.OpenRoot(name)
}

func syncBlobDirectory(root *os.Root) error {
	dir, err := root.Open(".")
	if err != nil {
		return err
	}
	defer dir.Close()
	return dir.Sync()
}

func (b handoffBlobs) open(create bool) (*os.Root, error) {
	if create {
		if err := os.MkdirAll(b.root, 0700); err != nil {
			return nil, err
		}
	}
	root, err := os.OpenRoot(b.root)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	if create {
		if err := root.Mkdir(handoffBlobDirectory, 0700); err != nil && !os.IsExist(err) {
			return nil, err
		}
		if err := syncBlobDirectory(root); err != nil {
			return nil, err
		}
	}
	return openBlobDirectory(root, handoffBlobDirectory)
}

// A handoff owns its UUID directory and one immutable payload. Opening each
// directory relative to its parent also confines access to the handoff store.
func (b handoffBlobs) put(id string, data []byte) (string, error) {
	if !validUUID(id) || len(data) == 0 || len(data) > handoffPayloadLimit {
		return "", bad("Invalid handoff blob")
	}
	root, err := b.open(true)
	if err != nil {
		return "", err
	}
	defer root.Close()
	if err := root.Mkdir(id, 0700); err != nil {
		return "", err
	}
	hash := bytesHash(data)
	complete := false
	defer func() {
		if !complete {
			_ = b.remove(id, hash)
		}
	}()
	dir, err := openBlobDirectory(root, id)
	if err != nil {
		return "", err
	}
	defer dir.Close()
	file, err := dir.OpenFile(hash, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		return "", err
	}
	if _, err = file.Write(data); err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err = errors.Join(err, closeErr); err != nil {
		return "", err
	}
	if err := syncBlobDirectory(dir); err != nil {
		return "", err
	}
	if err := syncBlobDirectory(root); err != nil {
		return "", err
	}
	complete = true
	return hash, nil
}

func regularHandoffBlob(dir *os.Root, hash string) (os.FileInfo, error) {
	info, err := dir.Lstat(hash)
	if err != nil {
		return nil, err
	}
	if !info.Mode().IsRegular() {
		return nil, errors.New("handoff blob requires a regular file")
	}
	return info, nil
}

func (b handoffBlobs) read(id, hash string) ([]byte, error) {
	if !validUUID(id) || !validDigest(hash) {
		return nil, bad("Invalid handoff blob identity")
	}
	root, err := b.open(false)
	if err != nil {
		return nil, err
	}
	defer root.Close()
	dir, err := openBlobDirectory(root, id)
	if err != nil {
		return nil, err
	}
	defer dir.Close()
	info, err := regularHandoffBlob(dir, hash)
	if err != nil {
		return nil, err
	}
	file, err := dir.Open(hash)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	if opened, err := file.Stat(); err != nil || !os.SameFile(info, opened) {
		return nil, errors.New("handoff blob changed during read")
	}
	data, err := io.ReadAll(io.LimitReader(file, handoffPayloadLimit+1))
	if err != nil {
		return nil, err
	}
	if len(data) > handoffPayloadLimit || bytesHash(data) != hash {
		return nil, errors.New("handoff blob integrity failure")
	}
	return data, nil
}

func (b handoffBlobs) remove(id, hash string) error {
	if !validUUID(id) || !validDigest(hash) {
		return bad("Invalid handoff blob identity")
	}
	root, err := b.open(false)
	if os.IsNotExist(err) {
		return nil
	}
	if err != nil {
		return err
	}
	defer root.Close()
	dir, err := openBlobDirectory(root, id)
	if os.IsNotExist(err) {
		return syncBlobDirectory(root)
	}
	if err != nil {
		return err
	}
	_, err = regularHandoffBlob(dir, hash)
	if err == nil {
		err = dir.Remove(hash)
	}
	_ = dir.Close()
	if err != nil && !os.IsNotExist(err) {
		return err
	}
	if err := root.Remove(id); err != nil && !os.IsNotExist(err) {
		return err
	}
	return syncBlobDirectory(root)
}

const blobNotFound = "Blob not found"

// readableBlob returns a blob's content once user may read it. A blob that is
// missing or that user can't read is a 404, and a project user can't open is
// the usual 403. The check doesn't hold a transaction during the disk read.
func (s *Store) readableBlob(ctx context.Context, user, project, hash string) ([]byte, error) {
	check := func() error {
		_, err := s.transaction(ctx, func(q *Queries) any {
			q.Exec("select id from orka.projects where id=$1 for share", project)
			s.member(q, user, project)
			if q.Require(q.One("select 1 from orka.blobs where project_id=$1 and hash=$2", project, hash) != nil, http.StatusNotFound, blobNotFound) {
				q.Require(s.blobReadable(q, user, project, hash), http.StatusNotFound, blobNotFound)
			}
			return nil
		})
		return err
	}
	if err := check(); err != nil {
		return nil, err
	}
	content, err := s.Blobs.Read(project, hash)
	if errors.Is(err, os.ErrNotExist) {
		// Cleanup or an access change may have raced the disk read.
		checkErr := check()
		var failure *HTTPError
		if errors.As(checkErr, &failure) && failure.Status == http.StatusForbidden {
			return nil, &HTTPError{Status: http.StatusNotFound, Message: blobNotFound}
		}
		if checkErr != nil {
			return nil, checkErr
		}
	}
	return content, err
}

func (s *Store) readBlob(q *Queries, project, hash string) []byte {
	if q.err != nil {
		return nil
	}
	v, err := s.Blobs.Read(project, hash)
	q.Check(err)
	return v
}
func (s *Store) putBlob(q *Queries, project string, bytes []byte) string {
	if q.err != nil {
		return ""
	}
	hash, err := s.Blobs.Put(project, bytes)
	q.Check(err)
	return hash
}
