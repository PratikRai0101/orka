package server

import (
	"bytes"
	"context"
	"encoding/hex"
	"fmt"
	"log"
	"maps"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

func TestBlobLinkKeySettings(t *testing.T) {
	selfHosted := map[string]string{"PUBLIC_URL": "https://orka.example.test"}
	managed := map[string]string{"PUBLIC_URL": "https://api.example.test", "RESEND_API_KEY": "fixture",
		"RESEND_FROM": "login@example.test", "SEND_EMAIL_HOOK_SECRET": "fixture"}
	withKey := func(env map[string]string, key string) map[string]string {
		env = maps.Clone(env)
		env["ORKA_BLOB_LINK_KEY"] = key
		return env
	}

	// Without a key, each self-hosted process signs with its own random key.
	first, err := SettingsFromEnv(selfHosted, false)
	if err != nil {
		t.Fatal(err)
	}
	second, err := SettingsFromEnv(selfHosted, false)
	if err != nil || len(first.blobLinkKey) != 32 || len(second.blobLinkKey) != 32 || bytes.Equal(first.blobLinkKey, second.blobLinkKey) {
		t.Fatalf("self-hosted processes need separate random keys: %v", err)
	}
	// Orka Cloud starts without links rather than failing.
	if cloud, err := SettingsFromEnv(managed, true); err != nil || cloud.blobLinkKey != nil {
		t.Fatalf("cloud without a key: %v, key set %v", err, cloud.blobLinkKey != nil)
	}
	// A link needs PUBLIC_URL for its address.
	if local, err := SettingsFromEnv(map[string]string{}, false); err != nil || local.blobLinkKey != nil {
		t.Fatalf("self-hosted without PUBLIC_URL: %v, key set %v", err, local.blobLinkKey != nil)
	}

	for _, env := range []map[string]string{selfHosted, managed} {
		for _, key := range []string{strings.Repeat("0f", 32), strings.Repeat("A1", 48)} {
			settings, err := SettingsFromEnv(withKey(env, key), env["RESEND_API_KEY"] != "")
			want, _ := hex.DecodeString(key)
			if err != nil || !bytes.Equal(settings.blobLinkKey, want) {
				t.Fatalf("%s key of %d bytes: %v", settings.Mode, len(want), err)
			}
		}
		for _, key := range []string{strings.Repeat("0f", 31), strings.Repeat("0f", 32) + "0", strings.Repeat("zz", 32), " " + strings.Repeat("0f", 32)} {
			_, err := SettingsFromEnv(withKey(env, key), env["RESEND_API_KEY"] != "")
			if err == nil || strings.Contains(err.Error(), strings.TrimSpace(key)) {
				t.Fatalf("invalid key %q: %v", key, err)
			}
		}
	}
	if _, err := SettingsFromEnv(map[string]string{"ORKA_BLOB_LINK_KEY": strings.Repeat("0f", 32)}, false); err == nil {
		t.Fatal("a key without PUBLIC_URL was accepted")
	}
}

// blobLinksFixture reads the protocol fixture that thencee also tests against.
func blobLinksFixture(t *testing.T) Object {
	t.Helper()
	raw, err := os.ReadFile("../../packages/protocol/fixtures/blob-links.json")
	if err != nil {
		t.Fatal(err)
	}
	fixture, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	return object(fixture)
}

func TestBlobLinksProtocolFixture(t *testing.T) {
	fixture := blobLinksFixture(t)
	for name, value := range map[string]any{"blobLinksRequest": fixture["request"], "blobLinksResponse": fixture["response"]} {
		if _, err := ValidateContract(name, value); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
	}
	for _, request := range array(fixture["invalidRequests"]) {
		if _, err := ValidateContract("blobLinksRequest", request); err == nil {
			t.Fatalf("accepted %v", request)
		}
	}
}

// The fixture's link carries a signature computed outside Go with openssl,
// over v1, project, hash, user and expiry joined by newlines.
func TestBlobLinkSignatureMatchesFixture(t *testing.T) {
	// The fixture's key is the bytes 0 to 31.
	key := make([]byte, 32)
	for i := range key {
		key[i] = byte(i)
	}
	fixture := blobLinksFixture(t)
	project := text(object(fixture["request"])["projectId"])
	user := "6f1ed002-ab56-4594-9d38-2c9a1e1f8a6b"
	link := object(array(object(fixture["response"])["links"])[0])
	got := blobLinkURL("https://api.example.test", key, project, text(link["hash"]), user, 1797437700)
	if got != text(link["url"]) {
		t.Fatalf("signed link\n got %s\nwant %s", got, link["url"])
	}
}

const signedOrigin = "https://api.example.test"

// signedBlobFixture is uploadTestBlob's project with signed links on.
func signedBlobFixture(t *testing.T, payload []byte) blobGetFixture {
	t.Helper()
	f := uploadTestBlob(t, payload)
	f.api.Settings.PublicURL, f.api.Settings.blobLinkKey = signedOrigin, randomBytes(32)
	return f
}

func (f blobGetFixture) link(user string, exp int64) string {
	return blobLinkURL(signedOrigin, f.api.Settings.blobLinkKey, f.project, f.hash, user, exp)
}

// fetch requests a link without an Authorization header.
func fetch(t *testing.T, api *API, method, link string, headers map[string]string) *httptest.ResponseRecorder {
	t.Helper()
	r := httptest.NewRequestWithContext(t.Context(), method, link, nil)
	for key, value := range headers {
		r.Header.Set(key, value)
	}
	res := httptest.NewRecorder()
	api.ServeHTTP(res, r)
	return res
}

func TestSignedBlobLinkServesTheBlob(t *testing.T) {
	payload := []byte("0123456789 signed blob payload")
	f := signedBlobFixture(t, payload)
	link := f.link(f.user, time.Now().Add(blobLinkLifetime).Unix())

	res := fetch(t, f.api, http.MethodGet, link, nil)
	if res.Code != http.StatusOK || !bytes.Equal(res.Body.Bytes(), payload) {
		t.Fatalf("GET: %d %q", res.Code, res.Body)
	}
	header := res.Header()
	for name, want := range map[string]string{
		"Content-Type": "application/octet-stream", "Content-Disposition": "attachment", "Content-Length": strconv.Itoa(len(payload)),
		"Referrer-Policy": "no-referrer", "X-Content-Type-Options": "nosniff", "ETag": `"` + f.hash + `"`, "Accept-Ranges": "bytes",
		"Content-Security-Policy": "default-src 'none'; frame-ancestors 'none'",
	} {
		if got := header.Get(name); got != want {
			t.Errorf("%s: %q, want %q", name, got, want)
		}
	}
	// The link's remaining lifetime, just under 15 minutes.
	cache := regexp.MustCompile(`^private, max-age=(\d+), immutable$`).FindStringSubmatch(header.Get("Cache-Control"))
	if age := 0; cache != nil {
		age, _ = strconv.Atoi(cache[1])
		if age < 890 || age > 900 {
			t.Errorf("Cache-Control: %q", header.Get("Cache-Control"))
		}
	} else {
		t.Errorf("Cache-Control: %q", header.Get("Cache-Control"))
	}
	if res := fetch(t, f.api, http.MethodHead, link, nil); res.Code != http.StatusOK || res.Body.Len() != 0 || res.Header().Get("Content-Length") != strconv.Itoa(len(payload)) {
		t.Fatalf("HEAD: %d %q %v", res.Code, res.Body, res.Header())
	}

	// A download resumes with a range, and If-Range keeps it only for this blob.
	for _, tc := range []struct {
		headers map[string]string
		status  int
		body    string
	}{
		{map[string]string{"Range": "bytes=2-5"}, http.StatusPartialContent, "2345"},
		{map[string]string{"Range": "bytes=2-5", "If-Range": `"` + f.hash + `"`}, http.StatusPartialContent, "2345"},
		{map[string]string{"Range": "bytes=2-5", "If-Range": `"` + strings.Repeat("0", 64) + `"`}, http.StatusOK, string(payload)},
		{map[string]string{"Range": "bytes=2-5", "If-Range": time.Now().UTC().Format(http.TimeFormat)}, http.StatusOK, string(payload)},
		{map[string]string{"If-None-Match": `"` + f.hash + `"`}, http.StatusNotModified, ""},
	} {
		res := fetch(t, f.api, http.MethodGet, link, tc.headers)
		if res.Code != tc.status || res.Body.String() != tc.body {
			t.Fatalf("%v: %d %q, want %d %q", tc.headers, res.Code, res.Body, tc.status, tc.body)
		}
		if tc.status == http.StatusPartialContent && res.Header().Get("Content-Range") != "bytes 2-5/"+strconv.Itoa(len(payload)) {
			t.Fatalf("Content-Range: %q", res.Header().Get("Content-Range"))
		}
	}

	if res := fetch(t, f.api, http.MethodPost, link, nil); res.Code != http.StatusMethodNotAllowed || res.Header().Get("Allow") != "GET, HEAD" {
		t.Fatalf("POST: %d %v", res.Code, res.Header())
	}
	// Without a key, the route doesn't exist.
	f.api.Settings.blobLinkKey = nil
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusNotFound {
		t.Fatalf("links off: %d %s", res.Code, res.Body)
	}
}

func TestSignedBlobLinkRefusesChangedOrExpiredLinks(t *testing.T) {
	f := signedBlobFixture(t, []byte("signed blob payload"))
	now := time.Now()
	exp := now.Add(blobLinkLifetime).Unix()
	link := f.link(f.user, exp)
	other := newID()
	signed := func(project, hash, user, expiry string) string {
		return signedOrigin + blobSignedPrefix + project + "/" + hash + "?u=" + user + "&exp=" + expiry + "&sig=" +
			blobLinkSignature(f.api.Settings.blobLinkKey, project, hash, user, expiry)
	}
	expiry := strconv.FormatInt(exp, 10)
	last := "A"
	if strings.HasSuffix(link, last) {
		last = "B"
	}
	for name, changed := range map[string]string{
		"signature":       link[:len(link)-1] + last,
		"no signature":    strings.Split(link, "&sig=")[0],
		"project":         strings.Replace(link, f.project, other, 1),
		"hash":            strings.Replace(link, f.hash, strings.Repeat("0", 64), 1),
		"user":            strings.Replace(link, "u="+f.user, "u="+other, 1),
		"padded expiry":   strings.Replace(link, "exp=", "exp=0", 1),
		"expired":         f.link(f.user, now.Unix()-1),
		"expires now":     f.link(f.user, now.Unix()),
		"too far ahead":   f.link(f.user, now.Add(blobLinkLifetime+59*time.Second).Unix()),
		"user not a UUID": signed(f.project, f.hash, "me", expiry),
		"expiry text":     signed(f.project, f.hash, f.user, "soon"),
		// The first u is the one signed, so another account can't go first.
		"user before": strings.Replace(link, "?u=", "?u="+other+"&u=", 1),
	} {
		res := fetch(t, f.api, http.MethodGet, changed, nil)
		if res.Code != http.StatusForbidden || res.Body.String() != `{"error":"Invalid or expired link"}` || res.Header().Get("Cache-Control") != "no-store" {
			t.Errorf("%s: %d %s %v", name, res.Code, res.Body, res.Header())
		}
	}
	// A few seconds of clock difference between API processes are allowed, and
	// no more.
	if res := fetch(t, f.api, http.MethodGet, f.link(f.user, now.Add(blobLinkLifetime+2*time.Second).Unix()), nil); res.Code != http.StatusOK {
		t.Fatalf("expiry within the allowed clock difference: %d %s", res.Code, res.Body)
	}
	if res := fetch(t, f.api, http.MethodGet, f.link(f.user, time.Now().Add(blobLinkLifetime+7*time.Second).Unix()), nil); res.Code != http.StatusForbidden {
		t.Fatalf("expiry past the allowed clock difference: %d %s", res.Code, res.Body)
	}
	// A later u changes nothing: the signature and the access check both take
	// the first, and the other account isn't a member.
	if res := fetch(t, f.api, http.MethodGet, link+"&u="+other, nil); res.Code != http.StatusOK || res.Body.String() != "signed blob payload" {
		t.Fatalf("a second u: %d %s", res.Code, res.Body)
	}
	for _, path := range []string{f.project, f.project + "/" + f.hash + "/more", "project/" + f.hash} {
		res := fetch(t, f.api, http.MethodGet, signedOrigin+blobSignedPrefix+path+"?u="+f.user+"&exp="+expiry, nil)
		if res.Code != http.StatusNotFound || res.Header().Get("Cache-Control") != "no-store" {
			t.Errorf("%s: %d %s %v", path, res.Code, res.Body, res.Header())
		}
	}
}

func TestSignedBlobLinkChecksAccessOnEveryFetch(t *testing.T) {
	exp := time.Now().Add(blobLinkLifetime).Unix()
	notFound := func(t *testing.T, f blobGetFixture, link, name string) {
		t.Helper()
		res := fetch(t, f.api, http.MethodGet, link, nil)
		if res.Code != http.StatusNotFound || res.Body.String() != `{"error":"Blob not found"}` || res.Header().Get("Cache-Control") != "no-store" {
			t.Fatalf("%s: %d %s %v", name, res.Code, res.Body, res.Header())
		}
	}
	f := signedBlobFixture(t, []byte("removed member"))
	link := f.link(f.user, exp)
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusOK {
		t.Fatalf("member: %d %s", res.Code, res.Body)
	}
	notFound(t, f, f.link(newID(), exp), "an account outside the project")
	if _, err := f.store.Pool.Exec(t.Context(), "delete from orka.members where project_id=$1 and user_id=$2", f.project, f.user); err != nil {
		t.Fatal(err)
	}
	notFound(t, f, link, "removed member")

	f = signedBlobFixture(t, []byte("deleted blob"))
	if _, err := f.store.Pool.Exec(t.Context(), "delete from orka.blobs where project_id=$1 and hash=$2", f.project, f.hash); err != nil {
		t.Fatal(err)
	}
	notFound(t, f, f.link(f.user, exp), "deleted blob")

	// Archiving or deleting the project ends its links as well.
	for name, change := range map[string]string{
		"archived project": "archived_at=now()",
		"deleted project":  "archived_at=now(),deleted_at=now(),purge_after=now()+interval '30 days'",
	} {
		f = signedBlobFixture(t, []byte(name))
		link := f.link(f.user, exp)
		if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusOK {
			t.Fatalf("%s, before: %d %s", name, res.Code, res.Body)
		}
		if _, err := f.store.Pool.Exec(t.Context(), "update orka.projects set "+change+" where id=$1", f.project); err != nil {
			t.Fatal(err)
		}
		notFound(t, f, link, name)
	}
}

// governedBlobFixture is a governed project where an owner and a member read
// shared memories. Signed links are on, and each user's token is their ID.
// Its pool counts project access queries like blob_readable_cache_test.go.
type governedBlobFixture struct {
	t                      *testing.T
	store                  *Store
	api                    *API
	owner, member, project string
}

func newGovernedBlobFixture(t *testing.T) *governedBlobFixture {
	t.Helper()
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed blob link tests")
	}
	config, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	config.ConnConfig.Tracer = blobReadTrace{}
	pool, err := pgxpool.NewWithConfig(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	store := &Store{Pool: pool, Blobs: &Blobs{Root: t.TempDir()}, Resolver: &JevResolver{}}
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	f := &governedBlobFixture{t: t, store: store, owner: newID(), member: newID(), project: newID()}
	f.exec("insert into orka.projects(id,name,revision,created_by,governed,policy,policy_revision) values($1,'Signed links',1,$2,true,$3,1)", f.project, f.owner, defaultProjectRules())
	t.Cleanup(func() {
		if _, err := store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", f.project); err != nil {
			t.Log(err)
		}
	})
	f.exec("insert into orka.members values($1,$2,'owner'),($1,$3,'member')", f.project, f.owner, f.member)
	f.api = NewAPI(store, AuthSettings{PublicURL: signedOrigin, blobLinkKey: randomBytes(32)}, "")
	f.api.Authenticate = func(_ context.Context, token string) (string, error) { return token, nil }
	return f
}

func (f *governedBlobFixture) exec(query string, args ...any) {
	f.t.Helper()
	if _, err := f.store.Pool.Exec(f.t.Context(), query, args...); err != nil {
		f.t.Fatal(err)
	}
}

// share stores content as the file of a new team memory and returns the
// memory's ID and the blob's hash.
func (f *governedBlobFixture) share(content string) (resource, hash string) {
	f.t.Helper()
	hash, err := f.store.Blobs.Put(f.project, []byte(content))
	if err != nil {
		f.t.Fatal(err)
	}
	resource = newID()
	f.exec("insert into orka.blobs(project_id,hash,size) values($1,$2,$3)", f.project, hash, len(content))
	f.exec("insert into orka.resources values($1,$2,1,$3)", f.project, resource, Object{"resourceId": resource, "projectId": f.project, "revision": 1,
		"kind": "memory", "source": "shared", "logicalPath": "shared/" + resource + ".md", "owner": f.owner,
		"files": []any{Object{"path": "note.md", "hash": hash, "size": len(content)}}})
	return resource, hash
}

// hide hides a memory from the member, as the owner can in Manage access.
func (f *governedBlobFixture) hide(resource string) {
	f.exec("insert into orka.resource_access values($1,$2,$3,$4)", f.project, resource, f.member, Object{"mode": "hidden"})
}

func (f *governedBlobFixture) link(user, hash string) string {
	return blobLinkURL(signedOrigin, f.api.Settings.blobLinkKey, f.project, hash, user, time.Now().Add(blobLinkLifetime).Unix())
}

func TestSignedBlobLinkFollowsTheItemsAccess(t *testing.T) {
	f := newGovernedBlobFixture(t)
	memory, hash := f.share("a memory the owner later hides\n")
	link := f.link(f.member, hash)
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusOK {
		t.Fatalf("readable memory: %d %s", res.Code, res.Body)
	}
	f.hide(memory)
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusNotFound {
		t.Fatalf("hidden memory: %d %s", res.Code, res.Body)
	}
	if res := fetch(t, f.api, http.MethodGet, f.link(f.owner, hash), nil); res.Code != http.StatusOK {
		t.Fatalf("the owner's link: %d %s", res.Code, res.Body)
	}
}

// Log lines for a signed link name its path and never its query, which holds
// the signature: not for a refusal, a server error or a panic.
func TestSignedBlobLinkLogsLeaveOutTheQuery(t *testing.T) {
	var logged bytes.Buffer
	previous := log.Writer()
	log.SetOutput(&logged)
	t.Cleanup(func() { log.SetOutput(previous) })

	f := signedBlobFixture(t, []byte("logged blob"))
	link := f.link(f.user, time.Now().Add(blobLinkLifetime).Unix())
	query := link[strings.Index(link, "?")+1:]
	for _, changed := range []string{link, strings.Replace(link, "sig=", "sig=x", 1), f.link(newID(), time.Now().Add(time.Minute).Unix())} {
		fetch(t, f.api, http.MethodGet, changed, nil)
	}
	// A corrupt file fails the read with a server error.
	if err := os.WriteFile(filepath.Join(f.store.Blobs.(*Blobs).Root, f.project, f.hash), []byte("corrupt"), 0o600); err != nil {
		t.Fatal(err)
	}
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusInternalServerError {
		t.Fatalf("corrupt blob: %d %s", res.Code, res.Body)
	}
	f.store.Blobs = &probeBlobStore{BlobStore: f.store.Blobs, onRead: func() { panic("blob read failed") }}
	if res := fetch(t, f.api, http.MethodGet, link, nil); res.Code != http.StatusInternalServerError {
		t.Fatalf("panic: %d %s", res.Code, res.Body)
	}

	path := blobSignedPrefix + f.project + "/" + f.hash
	output := logged.String()
	if !strings.Contains(output, "request_failed method=GET path="+path+" ") || !strings.Contains(output, "request_panic method=GET path="+path+" ") {
		t.Fatalf("expected the error and panic lines: %s", output)
	}
	for _, secret := range []string{query, "sig=", "exp=", "u=", link[strings.Index(link, "&sig=")+5:]} {
		if strings.Contains(output, secret) {
			t.Fatalf("log contains %q: %s", secret, output)
		}
	}
}

// Downloads are limited per client address, which honours TRUST_PROXY. The
// limit applies before the signature is checked.
func TestSignedBlobLinkLimitsRefusedLinksPerAddress(t *testing.T) {
	for _, trustProxy := range []bool{false, true} {
		api := NewAPI(&Store{}, AuthSettings{PublicURL: signedOrigin, blobLinkKey: randomBytes(32), TrustProxy: trustProxy}, "")
		link := blobLinkURL(signedOrigin, randomBytes(32), newID(), strings.Repeat("a", 64), newID(), time.Now().Add(time.Minute).Unix())
		from := func(forwarded string) *httptest.ResponseRecorder {
			return fetch(t, api, http.MethodGet, link, map[string]string{"X-Forwarded-For": forwarded})
		}
		for range blobLinkRefusalLimit {
			if res := from("203.0.113.9"); res.Code != http.StatusForbidden {
				t.Fatalf("within the limit: %d %s", res.Code, res.Body)
			}
		}
		res := from("203.0.113.9")
		if retry, _ := strconv.Atoi(res.Header().Get("Retry-After")); res.Code != http.StatusTooManyRequests || retry < 1 || retry > 60 || res.Header().Get("Cache-Control") != "no-store" {
			t.Fatalf("over the limit: %d %v", res.Code, res.Header())
		}
		// Behind a trusted proxy, another client keeps its own count.
		if res := from("198.51.100.7"); (res.Code == http.StatusForbidden) != trustProxy {
			t.Fatalf("another forwarded address, trust proxy %v: %d", trustProxy, res.Code)
		}
	}
}

// A download through a valid link counts against the link's account, wherever
// it comes from. Refused links count against their address in another bucket,
// so they never spend an account's downloads, and nor do link requests.
func TestSignedBlobLinkLimitsEachAccountsDownloads(t *testing.T) {
	f := signedBlobFixture(t, []byte("download limits"))
	f.api.Settings.TrustProxy = true
	exp := time.Now().Add(blobLinkLifetime).Unix()
	from := func(link, address string) *httptest.ResponseRecorder {
		t.Helper()
		return fetch(t, f.api, http.MethodGet, link, map[string]string{"X-Forwarded-For": address})
	}
	link := f.link(f.user, exp)
	// The account's own link, signed with another key.
	forged := blobLinkURL(signedOrigin, randomBytes(32), f.project, f.hash, f.user, exp)
	for range blobLinkRefusalLimit {
		if res := from(forged, "203.0.113.9"); res.Code != http.StatusForbidden {
			t.Fatalf("forged link: %d %s", res.Code, res.Body)
		}
	}
	if res := from(forged, "203.0.113.9"); res.Code != http.StatusTooManyRequests {
		t.Fatalf("forged links over the address limit: %d", res.Code)
	}
	if res := from(link, "203.0.113.9"); res.Code != http.StatusOK {
		t.Fatalf("the account's link from that address: %d %s", res.Code, res.Body)
	}
	for i := 1; i < blobDownloadLimit; i++ {
		if res := from(link, fmt.Sprintf("198.51.100.%d", i%250+1)); res.Code != http.StatusOK {
			t.Fatalf("download %d: %d %s", i+1, res.Code, res.Body)
		}
	}
	res := from(link, "192.0.2.1")
	if retry, _ := strconv.Atoi(res.Header().Get("Retry-After")); res.Code != http.StatusTooManyRequests || retry < 1 || retry > 60 || res.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("over the account's limit from a new address: %d %v", res.Code, res.Header())
	}
	// Another account's link from the same address is checked, not limited.
	if res := from(f.link(newID(), exp), "192.0.2.1"); res.Code != http.StatusNotFound {
		t.Fatalf("another account: %d %s", res.Code, res.Body)
	}
	// Link requests have their own count.
	r := httptest.NewRequestWithContext(t.Context(), http.MethodPost, signedOrigin+blobLinksPath,
		bytes.NewReader(jsonBytes(Object{"projectId": f.project, "hashes": []string{f.hash}})))
	r.Header.Set("Authorization", "Bearer token")
	r.Header.Set("Content-Type", "application/json")
	res = httptest.NewRecorder()
	f.api.ServeHTTP(res, r)
	if res.Code != http.StatusOK || len(array(answer(t, res, http.StatusOK)["links"])) != 1 {
		t.Fatalf("link request after the downloads: %d %s", res.Code, res.Body)
	}
}

// links asks for links as the account whose ID is token.
func (f *governedBlobFixture) links(ctx context.Context, token string, body any) *httptest.ResponseRecorder {
	f.t.Helper()
	r := httptest.NewRequestWithContext(ctx, http.MethodPost, signedOrigin+blobLinksPath, bytes.NewReader(jsonBytes(body)))
	r.Header.Set("Authorization", "Bearer "+token)
	r.Header.Set("Content-Type", "application/json")
	res := httptest.NewRecorder()
	f.api.ServeHTTP(res, r)
	return res
}

func answer(t *testing.T, res *httptest.ResponseRecorder, status int) Object {
	t.Helper()
	if res.Code != status {
		t.Fatalf("got %d %s, want %d", res.Code, res.Body, status)
	}
	value, err := decode(res.Body.Bytes())
	if err != nil {
		t.Fatal(err)
	}
	return object(value)
}

func TestBlobLinksSignEachReadableBlob(t *testing.T) {
	f := newGovernedBlobFixture(t)
	contents := []string{"first memory\n", "second memory, a little longer\n"}
	_, first := f.share(contents[0])
	_, second := f.share(contents[1])
	hidden, hiddenHash := f.share("hidden from the member\n")
	f.hide(hidden)
	unknown := strings.Repeat("0", 64)

	counts := map[string]int{}
	traced := context.WithValue(t.Context(), blobReadTraceKey{}, counts)
	before := time.Now()
	// A hidden blob and an unknown one look alike, and each hash is answered once.
	result := answer(t, f.links(traced, f.member, Object{"projectId": strings.ToUpper(f.project),
		"hashes": []string{first, hiddenHash, unknown, first, second}}), http.StatusOK)
	if _, err := ValidateContract("blobLinksResponse", result); err != nil {
		t.Fatalf("contract: %v %v", err, result)
	}
	if counts["project_access"] != 1 {
		t.Fatalf("the batch read project access %d times, want once", counts["project_access"])
	}
	if counts["begin isolation level repeatable read read only"] != 1 {
		t.Fatalf("the batch must read one read-only snapshot: %v", counts)
	}
	if missing := stringsOf(result["missing"]); !slices.Equal(missing, []string{hiddenHash, unknown}) {
		t.Fatalf("missing: %v", missing)
	}
	links := array(result["links"])
	if len(links) != 2 {
		t.Fatalf("links: %v", links)
	}
	for i, hash := range []string{first, second} {
		link := object(links[i])
		expires, err := time.Parse(time.RFC3339, text(link["expiresAt"]))
		if err != nil || link["hash"] != hash || number(link["size"]) != int64(len(contents[i])) ||
			expires.Before(before.Add(blobLinkLifetime-time.Second)) || expires.After(time.Now().Add(blobLinkLifetime)) {
			t.Fatalf("link %d: %v", i, link)
		}
		url := text(link["url"])
		if !strings.HasPrefix(url, signedOrigin+blobSignedPrefix+f.project+"/"+hash+"?u="+f.member+"&exp=") {
			t.Fatalf("url: %s", url)
		}
		if res := fetch(t, f.api, http.MethodGet, url, nil); res.Code != http.StatusOK || res.Body.String() != contents[i] {
			t.Fatalf("download %d: %d %s", i, res.Code, res.Body)
		}
	}

	if owner := answer(t, f.links(t.Context(), f.owner, Object{"projectId": f.project, "hashes": []string{hiddenHash}}), http.StatusOK); len(array(owner["links"])) != 1 {
		t.Fatalf("the owner reads the hidden memory: %v", owner)
	}
	if refused := answer(t, f.links(t.Context(), newID(), Object{"projectId": f.project, "hashes": []string{first}}), http.StatusForbidden); refused["code"] != "not_member" {
		t.Fatalf("an account outside the project: %v", refused)
	}
	many := make([]string, 201)
	for i := range many {
		many[i] = fmt.Sprintf("%064x", i)
	}
	if most := answer(t, f.links(t.Context(), f.member, Object{"projectId": f.project, "hashes": many[:200]}), http.StatusOK); len(stringsOf(most["missing"])) != 200 {
		t.Fatalf("200 hashes: %v", most)
	}
	for name, body := range map[string]any{
		"no hashes":       Object{"projectId": f.project, "hashes": []string{}},
		"201 hashes":      Object{"projectId": f.project, "hashes": many},
		"uppercase hash":  Object{"projectId": f.project, "hashes": []string{strings.ToUpper(first)}},
		"invalid project": Object{"projectId": "project", "hashes": []string{first}},
		"another field":   Object{"projectId": f.project, "hashes": []string{first}, "userId": f.owner},
		"not an object":   "links",
	} {
		if res := f.links(t.Context(), f.member, body); res.Code != http.StatusBadRequest {
			t.Errorf("%s: %d %s", name, res.Code, res.Body)
		}
	}

	instance := func() Object {
		return answer(t, fetch(t, f.api, http.MethodGet, signedOrigin+"/v2/instance", nil), http.StatusOK)
	}
	if number(instance()["blobLinks"]) != 1 {
		t.Fatalf("instance: %v", instance())
	}
	if res := fetch(t, f.api, http.MethodGet, signedOrigin+blobLinksPath, map[string]string{"Authorization": "Bearer " + f.member}); res.Code != http.StatusMethodNotAllowed || res.Header().Get("Allow") != http.MethodPost {
		t.Fatalf("GET: %d %v", res.Code, res.Header())
	}
	if res := fetch(t, f.api, http.MethodPost, signedOrigin+blobLinksPath, nil); res.Code != http.StatusUnauthorized {
		t.Fatalf("without a session: %d", res.Code)
	}
	// Without a key, neither the route nor the capability exists.
	f.api.Settings.blobLinkKey = nil
	if res := f.links(t.Context(), f.member, Object{"projectId": f.project, "hashes": []string{first}}); res.Code != http.StatusNotFound {
		t.Fatalf("links off: %d %s", res.Code, res.Body)
	}
	if _, ok := instance()["blobLinks"]; ok {
		t.Fatal("blobLinks advertised without a key")
	}
}

// pauseTrace holds the first query that starts with prefix until release is
// closed, and closes reached when it gets there.
type pauseTrace struct {
	prefix           string
	once             *sync.Once
	reached, release chan struct{}
}

func (p pauseTrace) TraceQueryStart(ctx context.Context, _ *pgx.Conn, query pgx.TraceQueryStartData) context.Context {
	if strings.HasPrefix(query.SQL, p.prefix) {
		p.once.Do(func() {
			close(p.reached)
			<-p.release
		})
	}
	return ctx
}

func (pauseTrace) TraceQueryEnd(context.Context, *pgx.Conn, pgx.TraceQueryEndData) {}

// A links request checks its hashes in a snapshot, so a push can lock the
// project row while the request is still checking.
func TestBlobLinksLeaveTheProjectRowToSync(t *testing.T) {
	dsn := os.Getenv("TEST_DATABASE_URL")
	if dsn == "" {
		t.Skip("set TEST_DATABASE_URL to run PostgreSQL-backed blob link tests")
	}
	trace := pauseTrace{prefix: "select hash,size from orka.blobs", once: &sync.Once{}, reached: make(chan struct{}), release: make(chan struct{})}
	config, err := pgxpool.ParseConfig(dsn)
	if err != nil {
		t.Fatal(err)
	}
	config.ConnConfig.Tracer = trace
	pool, err := pgxpool.NewWithConfig(t.Context(), config)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	store := &Store{Pool: pool, Blobs: &Blobs{Root: t.TempDir()}, Resolver: &JevResolver{}}
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	owner := newID()
	created, err := store.transaction(t.Context(), func(q *Queries) any {
		project, _ := store.createProject(q, owner, "Links and sync", false, nil, nil, false)
		return project
	})
	if err != nil {
		t.Fatal(err)
	}
	project := created.(string)
	api := NewAPI(store, AuthSettings{PublicURL: signedOrigin, blobLinkKey: randomBytes(32)}, "")
	api.Authenticate = func(context.Context, string) (string, error) { return owner, nil }

	done := make(chan *httptest.ResponseRecorder)
	go func() {
		r := httptest.NewRequestWithContext(context.Background(), http.MethodPost, signedOrigin+blobLinksPath,
			bytes.NewReader(jsonBytes(Object{"projectId": project, "hashes": []string{strings.Repeat("a", 64)}})))
		r.Header.Set("Authorization", "Bearer token")
		r.Header.Set("Content-Type", "application/json")
		res := httptest.NewRecorder()
		api.ServeHTTP(res, r)
		done <- res
	}()
	<-trace.reached
	tx, err := pool.Begin(t.Context())
	if err == nil {
		_, err = tx.Exec(t.Context(), "set local lock_timeout = '1s'")
	}
	if err == nil {
		_, err = tx.Exec(t.Context(), "select id from orka.projects where id=$1 for update", project)
	}
	close(trace.release)
	if tx != nil {
		_ = tx.Rollback(t.Context())
	}
	if err != nil {
		t.Fatalf("sync waited for the links request: %v", err)
	}
	if res := <-done; res.Code != http.StatusOK {
		t.Fatalf("links: %d %s", res.Code, res.Body)
	}
}

// Link requests are limited per account and per client address, and an
// invalid request counts too. Both limits apply before the database.
func TestBlobLinksLimitEachAccountAndAddress(t *testing.T) {
	api := NewAPI(&Store{}, AuthSettings{PublicURL: signedOrigin, blobLinkKey: randomBytes(32), TrustProxy: true}, "")
	api.Authenticate = func(_ context.Context, token string) (string, error) { return token, nil }
	ask := func(account, address string) *httptest.ResponseRecorder {
		t.Helper()
		return fetch(t, api, http.MethodPost, signedOrigin+blobLinksPath, map[string]string{"Authorization": "Bearer " + account, "X-Forwarded-For": address})
	}
	account := newID()
	for i := range blobLinkAccountLimit {
		if res := ask(account, fmt.Sprintf("192.0.2.%d", i+1)); res.Code != http.StatusBadRequest {
			t.Fatalf("account request %d: %d %s", i+1, res.Code, res.Body)
		}
	}
	if res := ask(account, "192.0.2.250"); res.Code != http.StatusTooManyRequests || res.Header().Get("Retry-After") == "" {
		t.Fatalf("over the account limit: %d %v", res.Code, res.Header())
	}
	for i := range blobLinkAddressLimit {
		if res := ask(newID(), "203.0.113.5"); res.Code != http.StatusBadRequest {
			t.Fatalf("address request %d: %d %s", i+1, res.Code, res.Body)
		}
	}
	refused := newID()
	if res := ask(refused, "203.0.113.5"); res.Code != http.StatusTooManyRequests {
		t.Fatalf("over the address limit: %d", res.Code)
	}
	// The address refused that request, so it left the account's count alone.
	for i := range blobLinkAccountLimit {
		if res := ask(refused, "203.0.113.6"); res.Code != http.StatusBadRequest {
			t.Fatalf("another address, request %d: %d", i+1, res.Code)
		}
	}
}

// thencee asks for links only in its granted projects, and gets them only for
// the kinds its grant reads. A link works without the credential. Without
// resource permissions, any other member gets links to every kind.
func TestHostedMCPCLIBlobLinks(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) {
			f := newCLIFixture(t, mode)
			f.api.Settings.blobLinkKey = randomBytes(32)
			desktop := newID()
			f.call(http.MethodPost, "/v2/devices", f.alice, Object{"id": desktop, "name": "Mac", "privateName": "Alice's Mac"}, 200)
			var hashes []string
			for _, kind := range []string{"memory", "skill"} {
				name := map[string]string{"memory": "content.md", "skill": "SKILL.md"}[kind]
				file := f.upload(f.alice, f.project, name, kind+" shared with the team\n", 200)
				f.call(http.MethodPost, "/v2/sync/push", f.alice, cliChange(f.project, desktop, cliResource(kind, newID(), file)), 200)
				hashes = append(hashes, text(file["hash"]))
			}
			access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
			cli := f.signIn(access)

			result := f.call(http.MethodPost, blobLinksPath, cli, Object{"projectId": f.project, "hashes": hashes}, 200)
			links := array(result["links"])
			if len(links) != 1 || field(links[0], "hash") != hashes[0] || !slices.Equal(stringsOf(result["missing"]), hashes[1:]) {
				t.Fatalf("a context grant reads memories and not skills: %v", result)
			}
			if res := fetch(t, f.api, http.MethodGet, text(field(links[0], "url")), nil); res.Code != http.StatusOK || res.Body.String() != "memory shared with the team\n" {
				t.Fatalf("download: %d %s", res.Code, res.Body)
			}
			// Alice belongs to Bob's project, but the grant leaves it out.
			if refused := f.call(http.MethodPost, blobLinksPath, cli, Object{"projectId": f.otherProject, "hashes": hashes[:1]}, 403); refused["code"] != "not_granted" {
				t.Fatalf("a project outside the grant: %v", refused)
			}

			f.exec("insert into orka.members values($1,$2,'member')", f.project, f.bob)
			result = f.call(http.MethodPost, blobLinksPath, f.bob, Object{"projectId": f.project, "hashes": hashes}, 200)
			if links = array(result["links"]); len(links) != 2 || len(array(result["missing"])) != 0 {
				t.Fatalf("another member, without resource permissions: %v", result)
			}
			if res := fetch(t, f.api, http.MethodGet, text(field(links[1], "url")), nil); res.Code != http.StatusOK || res.Body.String() != "skill shared with the team\n" {
				t.Fatalf("another member's download: %d %s", res.Code, res.Body)
			}
		})
	}
}
