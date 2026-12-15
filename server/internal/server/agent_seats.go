package server

import (
	"encoding/base64"
	"net/http"
	"regexp"
	"strings"
	"unicode"
)

const agentSeatsPath = "/v2/projects/agent-seats"
const agentSeatKeyPrefix = "thencee_agent_"

var agentSeatKeyPattern = regexp.MustCompile(`^` + agentSeatKeyPrefix + `[A-Za-z0-9_-]{43}$`)

const agentSeatSelect = `select a.id,a.project_id as "projectId",a.sponsor_id as "sponsorId",a.name,
	m.knowledge_role as "knowledgeRole",a.created_at as "createdAt",a.revoked_at as "revokedAt"
	from orka.agent_seats a left join orka.members m on m.project_id=a.project_id and m.user_id=a.id`

const agentSeatKeyColumns = `id,seat_id as "seatId",issued_by as "issuedBy",resource_uri as resource,
	write_granted as write,created_at as "createdAt",revoked_at as "revokedAt"`

func agentSeatKeyHash(raw string) string {
	return tokenHash("agent-seat:" + raw)
}

func (a *API) agentSeatRoute(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	s := a.Store
	switch r.Method {
	case http.MethodGet:
		project := r.URL.Query().Get("projectId")
		if !validUUID(project) {
			return nil, bad("Invalid project")
		}
		return s.transaction(r.Context(), func(q *Queries) any {
			q.One("select id from orka.projects where id=$1 for share", project)
			if !s.agentSeatManager(q, project, user) {
				return nil
			}
			seats := q.Rows(agentSeatSelect+` where a.project_id=$1 order by a.created_at,a.id`, project)
			keys := make(map[string][]Object, len(seats))
			for _, key := range q.Rows(`select `+agentSeatKeyColumns+` from orka.agent_seat_keys
				where seat_id in (select id from orka.agent_seats where project_id=$1) order by created_at,id`, project) {
				seat := text(key["seatId"])
				keys[seat] = append(keys[seat], key)
			}
			for _, seat := range seats {
				seatKeys := keys[text(seat["id"])]
				if seatKeys == nil {
					seatKeys = []Object{}
				}
				seat["keys"] = seatKeys
			}
			return Object{"seats": seats}
		})
	case http.MethodPost:
		raw, err := readJSON(w, r)
		if err != nil {
			return nil, err
		}
		value, err := ValidateContract("agentSeatAction", raw)
		if err != nil {
			return nil, err
		}
		input := object(value)
		return s.transaction(r.Context(), func(q *Queries) any {
			return a.agentSeatAction(q, user, input)
		})
	default:
		w.Header().Set("Allow", "GET, POST")
		return nil, &HTTPError{Status: http.StatusMethodNotAllowed, Message: "Method not allowed"}
	}
}

func (s *Store) agentSeatManager(q *Queries, project, user string) bool {
	p := s.projectAccess(q, project, user)
	return q.err == nil && q.Require(p["role"] == "owner" || p["role"] == "admin", 403, "Only Owners and Admins can manage agent seats")
}

func (a *API) agentSeatEndpoint(q *Queries, project string) string {
	if !q.Require(a.Settings.hostedMCP != nil, 409, "Hosted MCP is disabled") ||
		!q.Require(flag(q.One("select enabled from orka.hosted_mcp_project_access where project_id=$1", project)["enabled"]), 409, "Enable Hosted MCP for this project first") {
		return ""
	}
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if !q.Check(err) {
		return ""
	}
	return a.Settings.hostedMCP.serverURL(origin + hostedMCPPath)
}

func (a *API) agentSeatAction(q *Queries, user string, input Object) any {
	s := a.Store
	project, seatID, action := text(input["projectId"]), text(input["seatId"]), text(input["action"])
	q.One("select id from orka.projects where id=$1 for update", project)
	if !s.agentSeatManager(q, project, user) {
		return nil
	}
	if action == "create" {
		return a.createAgentSeat(q, project, user, input)
	}
	seat := q.One(agentSeatSelect+` where a.project_id=$1 and a.id=$2`, project, seatID)
	if !q.Require(seat != nil, 404, "Agent seat unavailable") {
		return nil
	}
	switch action {
	case "issue-key":
		return a.issueAgentSeatKey(q, project, user, seat, input)
	case "revoke-key":
		key := q.One(`update orka.agent_seat_keys set revoked_at=coalesce(revoked_at,clock_timestamp())
			where seat_id=$1 and id=$2 returning `+agentSeatKeyColumns, seatID, input["keyId"])
		if !q.Require(key != nil, 404, "Agent key unavailable") {
			return nil
		}
		s.appendLog(q, project, Object{"action": "agent_seat.key_revoked", "actor": user, "subject": seatID, "keyId": key["id"]},
			true, "agent-seat-key-revoked:"+text(key["id"]))
		return Object{"key": key}
	case "revoke-seat":
		if seat["revokedAt"] == nil {
			q.Exec("delete from orka.members where project_id=$1 and user_id=$2", project, seatID)
			q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
			s.pruneArtifactLinks(q, project)
			s.appendLog(q, project, Object{"action": "agent_seat.revoked", "actor": user, "subject": seatID}, true, nil)
		}
		return Object{"seat": q.One(agentSeatSelect+` where a.project_id=$1 and a.id=$2`, project, seatID)}
	}
	q.Check(bad("Unknown agent seat action"))
	return nil
}

func (a *API) createAgentSeat(q *Queries, project, user string, input Object) any {
	name := text(input["name"])
	if !q.Require(!strings.ContainsFunc(name, unicode.IsControl), 400, "Choose an agent name without control characters") {
		return nil
	}
	if kind := credentialKind(name); kind != "" {
		q.Check(credentialRefusal(kind))
		return nil
	}
	hash := Hash(Object{"name": name, "knowledgeRole": input["knowledgeRole"]})
	prior := q.One("select id,request_hash from orka.agent_seats where project_id=$1 and sponsor_id=$2 and creation_request=$3", project, user, input["requestId"])
	if prior != nil {
		if !q.Require(prior["request_hash"] == hash, 409, "Request ID reused with different choices") {
			return nil
		}
		return Object{"seat": q.One(agentSeatSelect+` where a.project_id=$1 and a.id=$2`, project, prior["id"])}
	}
	p := a.Store.projectAccess(q, project, user)
	if !q.Require(flag(p["knowledgeRoles"]), 409, "Switch the project to knowledge roles first") ||
		!q.Require(input["knowledgeRole"] != "contributor" || p["knowledgeRole"] == "contributor", 403, "Only contributors can sponsor an agent contributor") ||
		a.agentSeatEndpoint(q, project) == "" {
		return nil
	}
	seat := newID()
	q.Exec("insert into orka.agent_seats(id,project_id,sponsor_id,creation_request,request_hash,name) values($1,$2,$3,$4,$5,$6)",
		seat, project, user, input["requestId"], hash, name)
	q.Exec("insert into orka.members(project_id,user_id,role,knowledge_role) values($1,$2,'member',$3)", project, seat, input["knowledgeRole"])
	q.Exec("update orka.projects set policy_revision=policy_revision+1 where id=$1", project)
	a.Store.appendLog(q, project, Object{"action": "agent_seat.created", "actor": user, "subject": seat}, true, nil)
	return Object{"seat": q.One(agentSeatSelect+` where a.project_id=$1 and a.id=$2`, project, seat)}
}

func (a *API) issueAgentSeatKey(q *Queries, project, user string, seat, input Object) any {
	seatID := seat["id"]
	if !q.Require(strings.EqualFold(text(seat["sponsorId"]), user), 403, "Only the sponsor can issue keys for this agent seat") {
		return nil
	}
	prior := q.One("select "+agentSeatKeyColumns+" from orka.agent_seat_keys where seat_id=$1 and issued_by=$2 and issuance_request=$3", seatID, user, input["requestId"])
	if prior != nil {
		if !q.Require(prior["write"] == input["write"], 409, "Request ID reused with different choices") {
			return nil
		}
		return Object{"key": prior}
	}
	if !q.Require(seat["revokedAt"] == nil, 409, "This agent seat was revoked") {
		return nil
	}
	sponsor := a.Store.projectAccess(q, project, user)
	if !q.Require(!flag(input["write"]) || (sponsor["knowledgeRole"] == "contributor" && seat["knowledgeRole"] == "contributor"),
		403, "A write key requires a contributor agent and sponsor") {
		return nil
	}
	resource := a.agentSeatEndpoint(q, project)
	if resource == "" {
		return nil
	}
	credential := agentSeatKeyPrefix + base64.RawURLEncoding.EncodeToString(randomBytes(32))
	keyID := newID()
	key := q.One(`insert into orka.agent_seat_keys(id,seat_id,issued_by,issuance_request,key_hash,resource_uri,write_granted)
		values($1,$2,$3,$4,$5,$6,$7) returning `+agentSeatKeyColumns, keyID, seatID, user, input["requestId"],
		agentSeatKeyHash(credential), resource, input["write"])
	a.Store.appendLog(q, project, Object{"action": "agent_seat.key_issued", "actor": user, "subject": seatID, "keyId": keyID}, true, nil)
	return Object{"key": key, "credential": credential}
}

// The key is scoped to one MCP resource and project. The seat itself holds
// the project membership, and writes never inherit the sponsor's identity.
const activeAgentSeatKey = `select k.id as key_id,a.id,a.project_id,a.name,
	k.write_granted and m.knowledge_role='contributor'
		and (s.role='owner' or s.knowledge_role='contributor') as can_write
	from orka.agent_seat_keys k
	join orka.agent_seats a on a.id=k.seat_id and a.revoked_at is null
	join orka.projects p on p.id=a.project_id and p.knowledge_roles and p.archived_at is null and p.deleted_at is null
	join orka.members m on m.project_id=p.id and m.user_id=a.id and m.role='member'
	join orka.members s on s.project_id=p.id and s.user_id=a.sponsor_id and s.role in ('owner','admin')
	join orka.hosted_mcp_project_access h on h.project_id=p.id and h.enabled and k.created_at>=h.changed_at
	where k.revoked_at is null`

// Recheck under the same project lock as role changes and key revocation,
// before a write. A request authenticated before revocation may finish reads.
func (q *Queries) agentSeatMayWrite(user, project string) bool {
	grant, _ := q.ctx.Value(hostedMCPCallerKey{}).(*hostedMCPGrant)
	if grant == nil || !grant.agent {
		return true
	}
	row := q.One(activeAgentSeatKey+" and k.id=$1 and a.id=$2 and a.project_id=$3", grant.connectionID, user, project)
	return q.Require(flag(row["can_write"]), 403, "This agent key can no longer publish to the project")
}
