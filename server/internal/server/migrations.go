package server

import (
	"context"
	"fmt"
	"io/fs"
	"regexp"
	"sort"
	"strings"

	schema "github.com/whysosaket/orka-api/packages/server-core/migrations"
)

const InitialMigration = "001_initial.sql"

var LegacyMigrationNames = []string{"001_workspace.sql", "002_env.sql", "003_project_lifecycle.sql", "004_governance.sql", "005_management_logs.sql", "006_project_sources.sql", "007_mcp_oauth.sql", "008_onboarding.sql", "009_profile_details.sql", "010_role_policies.sql", "011_member_emails.sql"}
var managedMigrationName = regexp.MustCompile(`^[0-9]{3,}_[a-z0-9_]+\.sql$`)

// Servers built from public source 8ae9f97 or earlier record this migration
// as 010. The statements are the same and idempotent, so their ledger takes
// the canonical name, or drops the old row if it already has that name, and
// then gets the migrations it lacks.
var renamedMigrations = map[string]string{"010_unscored_memory_holds.sql": "020_unscored_memory_holds.sql"}

func legacySchemaError() error {
	return &HTTPError{Status: 500, Code: "ORKA_BASELINE_REQUIRED", Message: "This database does not use the current Orka baseline. A fully completed historical schema can be adopted with upgrade --reset-ledger; otherwise use a matching server version or a fresh database. Existing data and ledger were preserved."}
}
func (s *Store) Migrate(ctx context.Context, reset bool) error {
	return s.MigrateFS(ctx, reset, schema.Files)
}
func (s *Store) MigrateFS(ctx context.Context, reset bool, files fs.FS) error {
	return s.migrateFS(ctx, files, reset, false)
}

func (s *Store) migrateManaged(ctx context.Context) error {
	return s.migrateFS(ctx, schema.Files, false, true)
}

func migrationNames(files fs.FS) ([]string, error) {
	entries, err := fs.ReadDir(files, ".")
	if err != nil {
		return nil, err
	}
	names := []string{}
	for _, entry := range entries {
		if strings.HasSuffix(entry.Name(), ".sql") {
			names = append(names, entry.Name())
		}
	}
	sort.Strings(names)
	if !includes(names, InitialMigration) {
		return nil, &HTTPError{Status: 500, Message: "The initial Orka schema is missing from this server build."}
	}
	return names, nil
}

func (q *Queries) completedMigrations() []string {
	completed := []string{}
	for _, row := range q.Rows("select name from orka.schema_migrations") {
		completed = append(completed, text(row["name"]))
	}
	sort.Strings(completed)
	return completed
}

// Deploy jobs may apply pending files and rollback images may see a newer
// suffix. Both cases require agreement on the entire shared migration prefix.
// Deployment review ensures that the newer SQL is safe for both releases.
func compatibleManagedLedger(required, completed []string) bool {
	for index, name := range completed {
		if index < len(required) {
			if name != required[index] {
				return false
			}
			continue
		}
		if !managedMigrationName.MatchString(name) || !strings.HasPrefix(name, fmt.Sprintf("%03d_", index+1)) {
			return false
		}
	}
	return true
}

func managedMigrationError() error {
	return &HTTPError{Status: 500, Code: "ORKA_MANAGED_MIGRATIONS_REQUIRED", Message: "The database migration ledger is missing or incompatible with this managed release. Check the deployment migration job."}
}

func (s *Store) checkManagedMigrations(ctx context.Context) error {
	names, err := migrationNames(schema.Files)
	if err != nil {
		return err
	}
	_, err = s.read(ctx, func(q *Queries) any {
		if !flag(q.One("select to_regclass('orka.schema_migrations') is not null and to_regclass('orka.projects') is not null as installed")["installed"]) {
			q.Check(managedMigrationError())
			return nil
		}
		completed := q.completedMigrations()
		if len(completed) < len(names) || !compatibleManagedLedger(names, completed) {
			q.Check(managedMigrationError())
		}
		return nil
	})
	return err
}

func (s *Store) migrateFS(ctx context.Context, files fs.FS, reset, managed bool) error {
	names, err := migrationNames(files)
	if err != nil {
		return err
	}
	_, err = s.transaction(ctx, func(q *Queries) any {
		if managed {
			// Abort a contended DDL statement while the old API is serving.
			q.Exec("set local lock_timeout = '2s'")
		}
		q.Exec("select pg_advisory_xact_lock(72651209)")
		q.Exec("create schema if not exists orka")
		q.Exec("create table if not exists orka.schema_migrations(name text primary key)")
		if !managed {
			for previous, current := range renamedMigrations {
				if includes(names, current) && !includes(names, previous) {
					q.Exec("delete from orka.schema_migrations where name=$1 and exists (select 1 from orka.schema_migrations where name=$2)", previous, current)
					q.Exec("update orka.schema_migrations set name=$2 where name=$1", previous, current)
				}
			}
		}
		completed := q.completedMigrations()
		if managed && !compatibleManagedLedger(names, completed) {
			q.Check(managedMigrationError())
			return nil
		}
		if managed && len(completed) >= len(names) {
			return nil
		}
		unknown := false
		for _, name := range completed {
			unknown = unknown || !includes(names, name)
		}
		if unknown {
			all := len(completed) == len(LegacyMigrationNames)
			for _, name := range LegacyMigrationNames {
				all = all && includes(completed, name)
			}
			installed := flag(q.One("select to_regclass('orka.projects') is not null as installed")["installed"])
			if !reset || !all || !installed {
				q.Check(legacySchemaError())
				return nil
			}
			q.Exec("delete from orka.schema_migrations")
			q.Exec("insert into orka.schema_migrations(name) values($1)", InitialMigration)
			completed = []string{InitialMigration}
		}
		if len(completed) == 0 && len(q.Rows("select 1 from pg_tables where schemaname='orka' and tablename <> 'schema_migrations' limit 1")) > 0 {
			q.Check(legacySchemaError())
			return nil
		}
		for _, name := range names {
			if includes(completed, name) {
				continue
			}
			sql, err := fs.ReadFile(files, name)
			if !q.Check(err) {
				return nil
			}
			q.Exec(string(sql))
			q.Exec("insert into orka.schema_migrations(name) values($1)", name)
		}
		return nil
	})
	return err
}
