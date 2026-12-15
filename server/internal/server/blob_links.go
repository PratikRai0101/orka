package server

import (
	"bytes"
	"crypto/hmac"
	"crypto/sha256"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"

	"github.com/jackc/pgx/v5"
)

const (
	blobLinksPath    = "/v2/blobs/links"
	blobSignedPrefix = "/v2/blobs/signed/"
	// A link lasts 15 minutes. A download accepts an expiry a few seconds
	// later than that, for clock differences between API processes.
	blobLinkLifetime  = 15 * time.Minute
	blobLinkClockSkew = 5 * time.Second
	// Requests per minute in each API process: link requests, which sign up to
	// 200 links each, for one account and from one client address; downloads
	// through valid links for one account; and refused links from one address.
	blobLinkAccountLimit = 120
	blobLinkAddressLimit = 600
	blobDownloadLimit    = 1200
	blobLinkRefusalLimit = 1200
)

// configureBlobLinks reads ORKA_BLOB_LINK_KEY, the key that signs blob links.
// A link's address needs PUBLIC_URL. Without a key, a self-hosted server signs
// with a random key that lasts until the process exits, and Orka Cloud turns
// links off. Neither the key nor the setting's value is ever logged.
func configureBlobLinks(settings *AuthSettings, raw string) error {
	if raw == "" {
		if settings.Mode == "self-hosted" && settings.PublicURL != "" {
			settings.blobLinkKey = randomBytes(32)
		}
		return nil
	}
	key, err := hex.DecodeString(raw)
	if err != nil || len(key) < 32 || settings.PublicURL == "" {
		return fmt.Errorf("ORKA_BLOB_LINK_KEY must be at least 32 random hex-encoded bytes, and requires PUBLIC_URL")
	}
	settings.blobLinkKey = key
	return nil
}

// blobLinkSignature signs a link to one blob for one account until exp, the
// expiry in Unix seconds exactly as the link spells it.
func blobLinkSignature(key []byte, project, hash, user, exp string) string {
	mac := hmac.New(sha256.New, key)
	mac.Write([]byte("v1\n" + project + "\n" + hash + "\n" + user + "\n" + exp))
	return base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
}

// blobLinkURL is a signed link on origin. Every part of its query is already
// URL-safe: a UUID, digits and base64url.
func blobLinkURL(origin string, key []byte, project, hash, user string, exp int64) string {
	expiry := strconv.FormatInt(exp, 10)
	return origin + blobSignedPrefix + project + "/" + hash + "?u=" + user + "&exp=" + expiry +
		"&sig=" + blobLinkSignature(key, project, hash, user, expiry)
}

// blobLinks signs a download link for each requested blob that user may read,
// with the checks of the authenticated GET. A thencee credential must have the
// project in its grant, and reads only the kinds the grant allows. Every other
// hash is listed as missing, so an unreadable blob looks like a missing one.
func (a *API) blobLinks(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	key := a.Settings.blobLinkKey
	if key == nil {
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	if r.Method != http.MethodPost {
		w.Header().Set("Allow", http.MethodPost)
		return nil, &HTTPError{Status: http.StatusMethodNotAllowed, Message: "Method not allowed"}
	}
	if err := a.blobLinkLimits.allow(w, quota{"account/" + user, blobLinkAccountLimit},
		quota{"address/" + limitAddress(r, a.Settings), blobLinkAddressLimit}); err != nil {
		return nil, err
	}
	raw, err := readBytes(w, r, 64000)
	if err != nil {
		return nil, err
	}
	value, err := decode(raw)
	if err == nil {
		value, err = ValidateContract("blobLinksRequest", value)
	}
	if err != nil {
		return nil, err
	}
	input := object(value)
	project := strings.ToLower(text(input["projectId"]))
	hashes := []string{}
	for _, hash := range stringsOf(input["hashes"]) {
		if !slices.Contains(hashes, hash) {
			hashes = append(hashes, hash)
		}
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, err
	}
	s := a.Store
	// A read-only snapshot keeps every decision on one version of the project
	// without holding the project row that sync waits for, and its permission
	// inputs can't change, so one cache serves every hash. Each download
	// checks again under that row's lock.
	result, err := s.transactionWithOptions(r.Context(), pgx.TxOptions{IsoLevel: pgx.RepeatableRead, AccessMode: pgx.ReadOnly}, func(q *Queries) any {
		s.member(q, user, project)
		q.pullPermissions = newPermissionCache(user, project)
		readable := Object{}
		for _, row := range q.Rows("select hash,size from orka.blobs where project_id=$1 and hash=any($2)", project, hashes) {
			if s.blobReadable(q, user, project, text(row["hash"])) {
				readable[text(row["hash"])] = row["size"]
			}
		}
		return readable
	})
	if err != nil {
		return nil, err
	}
	sizes := result.(Object)
	exp := time.Now().Add(blobLinkLifetime).Unix()
	expiresAt := time.Unix(exp, 0).UTC().Format("2006-01-02T15:04:05.000Z")
	links, missing := []any{}, []any{}
	for _, hash := range hashes {
		size, ok := sizes[hash]
		if !ok {
			missing = append(missing, hash)
			continue
		}
		links = append(links, Object{"hash": hash, "size": size, "url": blobLinkURL(origin, key, project, hash, user, exp), "expiresAt": expiresAt})
	}
	return Object{"links": links, "missing": missing}, nil
}

// signedBlob serves a blob through a signed link, without an Authorization
// header. Every fetch checks again that the link's account may read the blob,
// so the link stops working once the account loses access. A link outlives a
// revoked thencee credential until it expires, because it names the account.
func (a *API) signedBlob(w http.ResponseWriter, r *http.Request) error {
	key := a.Settings.blobLinkKey
	if key == nil {
		return &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
	if r.Method != http.MethodGet && r.Method != http.MethodHead {
		w.Header().Set("Allow", "GET, HEAD")
		return &HTTPError{Status: http.StatusMethodNotAllowed, Message: "Method not allowed"}
	}
	// The signature needs no database, so it's checked before anything counts.
	project, hash, _ := strings.Cut(strings.TrimPrefix(r.URL.Path, blobSignedPrefix), "/")
	query := r.URL.Query()
	user, expiry := query.Get("u"), query.Get("exp")
	exp, err := strconv.ParseInt(expiry, 10, 64)
	now := time.Now()
	var refused *HTTPError
	switch {
	case !validUUID(project) || !validDigest(hash):
		refused = &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	case err != nil || !validUUID(user) || exp <= now.Unix() || exp > now.Add(blobLinkLifetime+blobLinkClockSkew).Unix() ||
		!hmac.Equal([]byte(query.Get("sig")), []byte(blobLinkSignature(key, project, hash, user, expiry))):
		refused = &HTTPError{Status: http.StatusForbidden, Message: "Invalid or expired link"}
	}
	// Refused links count per client address, and valid links per account, so
	// neither junk nor a shared address spends another account's downloads.
	if refused != nil {
		if err := a.blobRefusalLimits.allow(w, quota{limitAddress(r, a.Settings), blobLinkRefusalLimit}); err != nil {
			return err
		}
		return refused
	}
	if err := a.blobDownloadLimits.allow(w, quota{user, blobDownloadLimit}); err != nil {
		return err
	}
	content, err := a.Store.readableBlob(r.Context(), user, project, hash)
	var failure *HTTPError
	if errors.As(err, &failure) && failure.Status == http.StatusForbidden {
		// A link doesn't say whether its account can still open the project.
		return &HTTPError{Status: http.StatusNotFound, Message: blobNotFound}
	}
	if err != nil {
		return err
	}
	// Blobs store no content type, so a browser saves the file and never runs it.
	header := w.Header()
	header.Set("Content-Type", "application/octet-stream")
	header.Set("Content-Disposition", "attachment")
	header.Set("Cache-Control", "private, max-age="+strconv.FormatInt(max(0, exp-time.Now().Unix()), 10)+", immutable")
	header.Set("ETag", `"`+hash+`"`)
	http.ServeContent(w, r, "", time.Time{}, bytes.NewReader(content))
	return nil
}
