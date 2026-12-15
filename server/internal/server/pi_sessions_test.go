package server

import (
	"reflect"
	"strings"
	"testing"
)

func TestReadPiSessionFollowsPersistedLeaf(t *testing.T) {
	const header = `{"type":"session","version":3,"id":"52dabb6a-fa73-463e-abcb-0bc6bc459824","cwd":"/project"}`
	const root = `{"type":"message","id":"a","parentId":null,"message":{"role":"user","content":"Start here"}}`
	const abandoned = `{"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":[{"type":"text","text":"Abandoned branch"}]}}`
	const selected = `{"type":"message","id":"c","parentId":"a","message":{"role":"assistant","content":[{"type":"thinking","thinking":"not shown"},{"type":"text","text":"Selected branch"},{"type":"toolCall","name":"read"}]}}`
	const result = `{"type":"message","id":"d","parentId":"c","message":{"role":"toolResult","content":[{"type":"text","text":"not shown"}]}}`
	const custom = `{"type":"custom","id":"e","parentId":"d","data":{"text":"not shown"}}`
	deep := func(arrays int) string {
		return `{"type":"custom","id":"z","parentId":"a","data":` + strings.Repeat("[", arrays) + "null" + strings.Repeat("]", arrays) + "}"
	}

	for _, tc := range []struct {
		name    string
		records []string
		want    []SessionMessage
	}{
		{"branched conversation", []string{header, root, abandoned, selected, result, custom}, []SessionMessage{{"user", "Start here"}, {"assistant", "Selected branch"}}},
		{"version two", []string{strings.Replace(header, `"version":3`, `"version":2`, 1), root}, []SessionMessage{{"user", "Start here"}}},
		{"unsupported version", []string{strings.Replace(header, `"version":3`, `"version":1`, 1), root}, nil},
		{"non-integer format version", []string{strings.Replace(header, `"version":3`, `"version":3.0`, 1), root}, nil},
		{"relative working directory", []string{strings.Replace(header, `"/project"`, `"project"`, 1), root}, nil},
		{"noncanonical working directory", []string{strings.Replace(header, `"/project"`, `"/project/.."`, 1), root}, nil},
		{"invalid session id", []string{strings.Replace(header, "52dabb6a-fa73-463e-abcb-0bc6bc459824", "not-a-uuid", 1), root}, nil},
		{"UTF-8 BOM", []string{"\ufeff" + header, root}, nil},
		{"missing header", []string{root}, nil},
		{"duplicate id", []string{header, root, root}, nil},
		{"unresolved parent", []string{header, selected}, nil},
		{"invalid entry", []string{header, root, "null"}, nil},
		{"maximum desktop depth", []string{header, root, deep(126)}, []SessionMessage{{"user", "Start here"}}},
		{"exceeds desktop depth", []string{header, root, deep(127)}, nil},
		{"valid surrogate pair", []string{header, strings.Replace(root, "Start here", `\ud83d\ude80`, 1)}, []SessionMessage{{"user", "🚀"}}},
		{"unpaired surrogate", []string{header, strings.Replace(root, "Start here", `\ud83d`, 1)}, nil},
		{"overflowing number", []string{header, root, `{"type":"custom","id":"z","parentId":"a","data":1e400}`}, nil},
	} {
		t.Run(tc.name, func(t *testing.T) {
			const project = "12345678-1234-4123-8123-123456789012"
			data := []byte(strings.Join(tc.records, "\n") + "\n")
			store := &Store{Blobs: &Blobs{Root: t.TempDir()}}
			hash, err := store.Blobs.Put(project, data)
			if err != nil {
				t.Fatal(err)
			}
			q := &Queries{}
			got := store.readSession(q, Object{"kind": "session", "source": "pi", "projectId": project,
				"files": []Object{{"path": "session.jsonl", "hash": hash, "size": len(data)}}})
			if tc.want == nil {
				if e, ok := q.Err().(*HTTPError); !ok || e.Status != 422 || got != nil {
					t.Fatalf("invalid history accepted: %v, %v", got, q.Err())
				}
			} else if q.Err() != nil || !reflect.DeepEqual(got, tc.want) {
				t.Fatalf("got %v, %v; want %v", got, q.Err(), tc.want)
			}
		})
	}
}
