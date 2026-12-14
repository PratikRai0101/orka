package server

import (
	"bytes"
	"encoding/base64"
	"errors"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	_ "image/png"
	"net/http"
	"strings"
	"unicode"
	"unicode/utf8"

	_ "golang.org/x/image/webp"
)

const (
	inboxImageLimit        = 4
	inboxImageNameLimit    = 160
	inboxImageBytes        = 768 * 1024
	inboxTotalImageBytes   = 1024 * 1024
	inboxImageSideLimit    = 8_192
	inboxImagePixelLimit   = 16_000_000
	inboxWriteRequestBytes = 1_500_000 // Base64, plus room for the existing JSON fields.
)

var inboxImageTypes = []string{"image/png", "image/jpeg", "image/gif", "image/webp"}

func inboxImageRequestError(err error) error {
	if limit, ok := errors.AsType[*HTTPError](err); ok && limit.Status == http.StatusRequestEntityTooLarge {
		return &HTTPError{Status: http.StatusRequestEntityTooLarge,
			Message: "Request exceeds size limit. Inbox images can be at most 768 KiB each and 1 MiB combined."}
	}
	return err
}

type inboxImageInput struct {
	Name        string `json:"name"`
	ContentType string `json:"contentType"`
	Data        string `json:"data"`
	content     []byte
}

func validateInboxImages(images []inboxImageInput) error {
	if len(images) > inboxImageLimit {
		return bad("Attach up to 4 images")
	}
	total := 0
	for i := range images {
		attachment := &images[i]
		attachment.Name = strings.TrimSpace(attachment.Name)
		if attachment.Name == "" || utf8.RuneCountInString(attachment.Name) > inboxImageNameLimit || strings.ContainsFunc(attachment.Name, unicode.IsControl) {
			return bad("Enter an image name up to 160 characters on one line")
		}
		if !includes(inboxImageTypes, attachment.ContentType) {
			return bad("Attach PNG, JPEG, GIF, or WebP images")
		}
		if len(attachment.Data) > base64.StdEncoding.EncodedLen(inboxImageBytes) {
			return &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Each image must be at most 768 KiB"}
		}
		content, err := base64.StdEncoding.Strict().DecodeString(attachment.Data)
		if err != nil || len(content) == 0 {
			return bad("Supply image data as standard base64")
		}
		if len(content) > inboxImageBytes {
			return &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Each image must be at most 768 KiB"}
		}
		if http.DetectContentType(content) != attachment.ContentType {
			return bad("Image data must match its declared PNG, JPEG, GIF, or WebP type")
		}
		total += len(content)
		if total > inboxTotalImageBytes {
			return &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Images must be at most 1 MiB combined"}
		}
		config, _, err := image.DecodeConfig(bytes.NewReader(content))
		if err != nil || config.Width < 1 || config.Height < 1 {
			return bad("Attach an image with a readable PNG, JPEG, GIF, or WebP header")
		}
		if config.Width > inboxImageSideLimit || config.Height > inboxImageSideLimit || config.Width*config.Height > inboxImagePixelLimit {
			return bad("Use images up to 8,192 pixels per side and 16 megapixels")
		}
		attachment.content = content
	}
	return nil
}

type inboxImageOwner string

const (
	inboxImageMessage inboxImageOwner = "message_id"
	inboxImageReply   inboxImageOwner = "reply_id"
)

func (owner inboxImageOwner) columns(id string) string {
	return `,(select jsonb_agg(jsonb_build_object('id',image.id,'name',image.name,'contentType',image.content_type)
		order by image.position) from orka.inbox_images image where image.` + string(owner) + "=" + id + ") as images"
}

func (owner inboxImageOwner) save(q *Queries, id string, created bool, images []inboxImageInput, conflict string) bool {
	if !created {
		saved := q.Rows("select name,content_type,content from orka.inbox_images where "+string(owner)+"=$1 order by position", id)
		if !q.Require(len(saved) == len(images), http.StatusConflict, conflict) {
			return false
		}
		for i, image := range images {
			row := saved[i]
			content, _ := row["content"].([]byte)
			if !q.Require(image.Name == row["name"] && image.ContentType == row["content_type"] &&
				bytes.Equal(image.content, content), http.StatusConflict, conflict) {
				return false
			}
		}
		return true
	}
	for position, image := range images {
		q.Exec("insert into orka.inbox_images (id,"+string(owner)+",position,name,content_type,content) values ($1,$2,$3,$4,$5,$6)",
			newID(), id, position, image.Name, image.ContentType, image.content)
	}
	return q.Err() == nil
}

func omitEmptyInboxImages(row Object) {
	if row["images"] == nil {
		delete(row, "images")
	}
}

func inboxImageRouteID(path string) (messageID, imageID string, ok bool) {
	rest, found := strings.CutPrefix(path, inboxPath+"/")
	messageID, imageID, image := strings.Cut(rest, "/images/")
	return strings.ToLower(messageID), strings.ToLower(imageID), found && image && validUUID(messageID) && validUUID(imageID)
}

func (a *API) serveInboxImage(w http.ResponseWriter, r *http.Request, user, messageID, imageID string) error {
	if r.Method != http.MethodGet {
		w.Header().Set("Allow", http.MethodGet)
		return &HTTPError{Status: http.StatusMethodNotAllowed, Message: "Method not allowed"}
	}
	result, err := a.Store.read(r.Context(), func(q *Queries) any {
		row := q.One(`select a.content_type,a.content from orka.inbox_images a
			left join orka.inbox_replies r on r.id=a.reply_id
			join orka.inbox_messages i on i.id=coalesce(a.message_id,r.message_id)
			where i.id=$4 and a.id=$5 and `+inboxVisibility, user, nil, true, messageID, imageID)
		q.Require(row != nil, http.StatusNotFound, "Inbox image unavailable")
		return row
	})
	if err != nil {
		return err
	}
	image := object(result)
	w.Header().Set("Content-Type", text(image["content_type"]))
	w.Header().Set("Content-Disposition", "inline")
	w.Header().Set("Cross-Origin-Resource-Policy", "same-origin")
	_, _ = w.Write(image["content"].([]byte))
	return nil
}
