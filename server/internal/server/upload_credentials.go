package server

// scannedFileLimit is the largest file a memory, plan or skill may hold. Blob
// uploads scan files up to this size for credentials. A larger blob can only
// belong to a session, which has checks of its own.
const scannedFileLimit = 1_000_000

// scannedBlobKinds use the upload-time scan. Session content has its own checks.
var scannedBlobKinds = []string{"memory", "plan", "skill"}

// blobSecretKind scans an uploaded blob for a high-confidence credential. It
// is nil for a blob too large to belong to a memory, plan or skill.
func blobSecretKind(content []byte) any {
	if len(content) > scannedFileLimit {
		return nil
	}
	return credentialKind(string(content))
}

// refuseCredentials checks the metadata teammates can read. For memories,
// plans and skills, it also reads each blob's scan result, scanning a legacy
// blob here if no upload-time result exists.
func (s *Store) refuseCredentials(q *Queries, project string, resource Object) {
	if q.err != nil || flag(resource["deleted"]) {
		return
	}
	memory := object(resource["memory"])
	for _, value := range []any{resource["title"], resource["logicalPath"], memory["topic"], memory["scope"]} {
		if kind := credentialKind(text(value)); kind != "" {
			q.Check(credentialRefusal(kind))
			return
		}
	}
	files := array(resource["files"])
	hashes := make([]string, 0, len(files))
	for _, file := range files {
		if kind := credentialKind(text(field(file, "path"))); kind != "" {
			q.Check(credentialRefusal(kind))
			return
		}
		hashes = append(hashes, text(field(file, "hash")))
	}
	if !includes(scannedBlobKinds, text(resource["kind"])) {
		return
	}
	for _, row := range q.Rows("select hash,secret_kind from orka.blobs where project_id=$1 and hash=any($2::text[]) order by hash", project, hashes) {
		kind, scanned := row["secret_kind"].(string)
		if !scanned {
			kind = credentialKind(string(s.readBlob(q, project, text(row["hash"]))))
			q.Exec("update orka.blobs set secret_kind=$3 where project_id=$1 and hash=$2", project, row["hash"], kind)
		}
		if kind != "" {
			q.Check(credentialRefusal(kind))
			return
		}
	}
}
