package migrations

import "testing"

func TestFeatureMigrationsEmbedded(t *testing.T) {
	for _, name := range []string{
		"018_handoffs.sql",
		"021_hosted_mcp.sql",
		"022_private_cloud.sql",
		"023_team_session_blob_intents.sql",
		"024_private_cloud_mcp_read.sql",
		"025_hosted_mcp_project_access.sql",
		"026_hosted_mcp_resource.sql",
		"028_hosted_mcp_write_scope.sql",
		"029_inbox.sql",
		"030_inbox_message_metadata.sql",
		"031_inbox_replies.sql",
		"032_inbox_source_agent.sql",
		"033_inbox_agent_identity.sql",
		"034_inbox_agent_assignments.sql",
		"035_feedback.sql",
		"036_inbox_images.sql",
		"037_product_feedback.sql",
		"038_snapshot_source_checks.sql",
		"039_private_item_projects.sql",
		"040_handoff_projects.sql",
		"041_cli_credentials.sql",
		"042_knowledge_roles.sql",
		"043_sync_requests.sql",
		"044_resource_retention.sql",
		"045_capture_preferences.sql",
		"046_intake.sql",
		"047_intake_queue.sql",
		"048_agent_seats.sql",
		"049_connection_revert.sql",
		"050_dashboard_metrics_access.sql",
		"051_onboarding_invites_profile.sql",
		"052_sync_request_delivery.sql",
		"053_hosted_mcp_refresh_retry.sql",
	} {
		if _, err := Files.ReadFile(name); err != nil {
			t.Fatal(err)
		}
	}
}
