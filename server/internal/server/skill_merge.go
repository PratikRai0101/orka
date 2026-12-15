package server

import (
	"maps"
	"net/http"
	"slices"
)

const (
	skillMergeCapability = "skillMerge"
	skillMergeConflict   = "skill_merge_conflict"
)

// A skill file is the published blob plus its executable bit. Taking both
// together avoids synthesizing bytes or permissions for an executable.
func skillMergeValue(base, current, incoming any) (any, bool) {
	before, accepted, proposed := Canonical(base), Canonical(current), Canonical(incoming)
	switch {
	case proposed == before:
		return current, true
	case accepted == before || accepted == proposed:
		return incoming, true
	default:
		return nil, false
	}
}

func (s *Store) mergeSkill(q *Queries, user, project string, base, current, incoming Object) Object {
	reader := Reader{Store: s, User: user}
	if !q.RequireCode(base != nil && !flag(base["deleted"]) && reader.historicalReadable(q, base),
		http.StatusConflict, skillMergeConflict, "Skill base is unavailable; refresh and review the current package") {
		return nil
	}
	// Operating-system metadata is no part of a skill, so the merge leaves it
	// out of all three versions, and the merged revision holds none.
	b, c, n := fileMap(base), fileMap(current), fileMap(incoming)
	paths := []string{}
	for _, manifest := range []map[string]Object{b, c, n} {
		maps.DeleteFunc(manifest, func(path string, _ Object) bool { return osMetadata(path) })
		for path := range manifest {
			paths = append(paths, path)
		}
	}
	paths = unique(paths)
	slices.Sort(paths)
	merged := []any{}
	conflicts := []string{}
	for _, path := range paths {
		chosen, ok := skillMergeValue(b[path], c[path], n[path])
		if !ok {
			conflicts = append(conflicts, path)
		} else if file := object(chosen); file != nil {
			merged = append(merged, file)
		}
	}
	if len(conflicts) != 0 {
		q.Check(&HTTPError{Status: http.StatusConflict, Code: skillMergeConflict,
			Message: "Skill files changed in both versions; review the overlapping changes",
			Detail:  Object{"paths": conflicts}})
		return nil
	}

	resource := merge(incoming, Object{"files": merged})
	for _, field := range []string{"title", "contextSources"} {
		value, ok := skillMergeValue(base[field], current[field], incoming[field])
		if !q.RequireCode(ok, http.StatusConflict, skillMergeConflict,
			"Skill metadata changed in both versions; review the current package") {
			return nil
		}
		if value == nil {
			delete(resource, field)
		} else {
			resource[field] = value
		}
	}
	_, err := ValidateContract("resourceInput", resource)
	if !q.RequireCode(err == nil && compatibleSkillPaths(merged), http.StatusConflict, skillMergeConflict,
		"The combined skill manifest cannot be installed; review the current package") {
		return nil
	}

	// A branch may add a link to a path that the other branch removed. Check
	// the assembled SKILL.md against every removed file from either side.
	inputFiles := withoutOSMetadata(slices.Concat(array(base["files"]), array(current["files"]), array(incoming["files"])))
	check := &Queries{ctx: q.ctx, db: q.db}
	s.checkSkillLinks(check, project, Object{"kind": "skill", "files": inputFiles}, resource)
	if invalid, ok := check.err.(*HTTPError); ok && invalid.Status == http.StatusBadRequest {
		q.RequireCode(false, http.StatusConflict, skillMergeConflict, invalid.Message)
	} else {
		q.Check(check.err)
	}
	return resource
}

// Independently added files must fit one portable skill directory. Use the
// same checks that protect the final downloadable archive.
func compatibleSkillPaths(files []any) bool {
	paths := make(map[string]bool, len(files))
	for _, file := range files {
		if !addArtifactZIPPath(paths, text(field(file, "path"))) {
			return false
		}
	}
	return true
}
