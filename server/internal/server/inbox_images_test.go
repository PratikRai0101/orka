package server

import (
	"bytes"
	"encoding/base64"
	"image"
	"image/png"
	"math/rand/v2"
	"net/http"
	"reflect"
	"strings"
	"testing"
)

func inboxTestPNG(t *testing.T, width int) []byte {
	t.Helper()
	pixels := image.NewNRGBA(image.Rect(0, 0, width, width))
	random := rand.NewPCG(1, 2)
	for i := range pixels.Pix {
		pixels.Pix[i] = byte(random.Uint64())
	}
	var out bytes.Buffer
	if err := png.Encode(&out, pixels); err != nil {
		t.Fatal(err)
	}
	return out.Bytes()
}

func inboxTestImage(name string, image []byte) Object {
	return Object{"name": name, "contentType": "image/png", "data": base64.StdEncoding.EncodeToString(image)}
}

func TestInboxHTTPImages(t *testing.T) {
	fixture := newInboxHTTPFixture(t)
	get, post := http.MethodGet, http.MethodPost
	pngImage := inboxTestPNG(t, 8)
	first := inboxTestImage("first.png", pngImage)
	second := inboxTestImage("second.png", inboxTestPNG(t, 9))
	images := []Object{first, second}
	draft := Object{"id": newID(), "title": "Image fixture", "body": "**Synthetic fixture**\nSecond line.",
		"projectId": fixture.project, "metadata": Object{"test": "inbox"}, "images": images}
	message := fixture.call(post, inboxPath+"?details=1", fixture.owner, draft, http.StatusOK)
	messagePath := inboxPath + "/" + text(message["id"])
	attachments := array(message["images"])
	if len(attachments) != 2 || field(attachments[0], "name") != first["name"] ||
		field(attachments[1], "name") != second["name"] || field(attachments[0], "data") != nil {
		t.Fatalf("send returned unexpected image metadata: %v", message)
	}
	if retry := fixture.call(post, inboxPath, fixture.owner, draft, http.StatusOK); !reflect.DeepEqual(retry["images"], message["images"]) {
		t.Fatalf("send retry did not preserve stored image IDs: %v", retry)
	}
	fixture.call(post, inboxPath, fixture.owner, merge(draft, Object{"images": []Object{second, first}}), http.StatusConflict)
	detail := fixture.call(get, messagePath+"?details=1&images=1", fixture.member, nil, http.StatusOK)
	if detail["body"] != draft["body"] || field(detail["metadata"], "test") != "inbox" || !reflect.DeepEqual(detail["images"], message["images"]) {
		t.Fatalf("detail lost original message content or attachments: %v", detail)
	}
	if legacy := fixture.call(get, messagePath+"?details=1", fixture.member, nil, http.StatusOK); legacy["images"] != nil {
		t.Fatalf("legacy detail unexpectedly returned images: %v", legacy)
	}
	list := fixture.call(get, inboxPath+"?images=1", fixture.member, nil, http.StatusOK)
	if list["imagesSupported"] != true || field(array(list["items"])[0], "images") != nil {
		t.Fatalf("list did not advertise capability without embedding images: %v", list)
	}
	plain := fixture.call(post, inboxPath+"?images=1", fixture.owner, Object{"id": newID(), "title": "Legacy", "body": "Plain text."}, http.StatusOK)
	if _, exists := plain["images"]; exists {
		t.Fatalf("plain text write returned an image field: %v", plain)
	}

	imageID := text(field(attachments[0], "id"))
	imagePath := messagePath + "/images/" + imageID
	checkRead := func(path, user string) {
		t.Helper()
		read := fixture.request(get, path, user, nil)
		if read.Code != http.StatusOK || !bytes.Equal(read.Body.Bytes(), pngImage) ||
			read.Header().Get("Cache-Control") != "no-store" || read.Header().Get("Content-Type") != "image/png" ||
			read.Header().Get("X-Content-Type-Options") != "nosniff" {
			t.Fatalf("unexpected image read: status %d, headers %v", read.Code, read.Header())
		}
	}
	checkRead(imagePath, fixture.member)
	checkRead(dashboardBridgePrefix+imagePath, fixture.member)
	fixture.call(get, imagePath, "", nil, http.StatusUnauthorized)
	fixture.call(get, imagePath, fixture.outsider, nil, http.StatusNotFound)
	fixture.call(get, dashboardBridgePrefix+imagePath, fixture.outsider, nil, http.StatusNotFound)
	fixture.call(get, inboxPath+"/"+text(plain["id"])+"/images/"+imageID, fixture.owner, nil, http.StatusNotFound)

	replyDraft := Object{"id": newID(), "body": "Reply with image.", "images": []Object{first}}
	reply := fixture.call(post, messagePath+"/replies", fixture.member, replyDraft, http.StatusOK)
	replyImages := array(reply["images"])
	if len(replyImages) != 1 {
		t.Fatalf("reply did not return its image: %v", reply)
	}
	if retry := fixture.call(post, messagePath+"/replies", fixture.member, replyDraft, http.StatusOK); !reflect.DeepEqual(retry, reply) {
		t.Fatalf("reply retry returned another reply or image: %v", retry)
	}
	fixture.call(post, messagePath+"/replies", fixture.member, merge(replyDraft, Object{"images": []Object{second}}), http.StatusConflict)
	replies := fixture.call(get, messagePath+"/replies?images=1", fixture.owner, nil, http.StatusOK)
	if items := array(replies["items"]); len(items) != 1 || !reflect.DeepEqual(field(items[0], "images"), replyImages) {
		t.Fatalf("reply image missing in thread: %v", replies)
	}
	replyImagePath := messagePath + "/images/" + text(field(replyImages[0], "id"))
	checkRead(replyImagePath, fixture.owner)
	fixture.exec("delete from orka.members where project_id=$1 and user_id=$2", fixture.project, fixture.member)
	fixture.call(get, replyImagePath, fixture.member, nil, http.StatusNotFound)
	fixture.call(get, imagePath, fixture.member, nil, http.StatusNotFound)

	private := fixture.call(post, inboxPath, fixture.owner, Object{
		"id": newID(), "title": "Private image", "body": "Private fixture.", "images": []Object{first},
	}, http.StatusOK)
	privateImage := field(array(private["images"])[0], "id")
	privatePath := inboxPath + "/" + text(private["id"]) + "/images/" + text(privateImage)
	checkRead(privatePath, fixture.owner)
	fixture.call(get, privatePath, fixture.member, nil, http.StatusNotFound)
	fixture.exec("delete from orka.inbox_messages where id=$1", message["id"])
	fixture.call(get, imagePath, fixture.owner, nil, http.StatusNotFound)
	fixture.call(get, replyImagePath, fixture.owner, nil, http.StatusNotFound)
}

func TestInboxHTTPImageLimits(t *testing.T) {
	fixture := newInboxHTTPFixture(t)
	large := inboxTestImage("large.png", inboxTestPNG(t, 370))
	imageBytes := inboxTestPNG(t, 8)
	small := inboxTestImage("small.png", imageBytes)
	tooLarge := inboxTestImage("huge.png", make([]byte, inboxImageBytes+1))
	var wide bytes.Buffer
	if err := png.Encode(&wide, image.NewGray(image.Rect(0, 0, inboxImageSideLimit+1, 1))); err != nil {
		t.Fatal(err)
	}
	draft := Object{"id": newID(), "title": "Image validation", "body": "Synthetic image fixture."}
	thread := fixture.call(http.MethodPost, inboxPath, fixture.owner, draft, http.StatusOK)
	for _, test := range []struct {
		name   string
		images []Object
		status int
		error  string
	}{
		{"count", []Object{small, small, small, small, small}, 400, "up to 4 images"},
		{"individual", []Object{tooLarge}, 413, "768 KiB"},
		{"combined", []Object{large, large}, 413, "1 MiB combined"},
		{"format", []Object{merge(small, Object{"contentType": "image/svg+xml"})}, 400, "PNG, JPEG, GIF, or WebP"},
		{"type mismatch", []Object{merge(small, Object{"contentType": "image/jpeg"})}, 400, "match its declared"},
		{"header", []Object{inboxTestImage("partial.png", imageBytes[:8])}, 400, "readable PNG"},
		{"dimensions", []Object{inboxTestImage("wide.png", wide.Bytes())}, 400, "8,192 pixels"},
		{"base64", []Object{merge(small, Object{"data": "invalid base64"})}, 400, "standard base64"},
		{"filename", []Object{merge(small, Object{"name": strings.Repeat("n", 161)})}, 400, "160 characters"},
	} {
		draft := merge(draft, Object{"id": newID(), "images": test.images})
		reply := Object{"id": newID(), "body": "Synthetic reply.", "images": test.images}
		path := inboxPath + "/" + text(thread["id"]) + "/replies"
		results := []Object{
			fixture.call(http.MethodPost, inboxPath, fixture.owner, draft, test.status),
			fixture.call(http.MethodPost, path, fixture.owner, reply, test.status),
		}
		for _, result := range results {
			if !strings.Contains(text(result["error"]), test.error) {
				t.Fatalf("%s: unexpected error: %v", test.name, result)
			}
		}
		fixture.call(http.MethodPost, inboxPath, fixture.owner, merge(draft, Object{"images": []Object{small}}), http.StatusOK)
		fixture.call(http.MethodPost, path, fixture.owner, merge(reply, Object{"images": []Object{small}}), http.StatusOK)
	}
}
