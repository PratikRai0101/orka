import { readFileSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";

const catalogue = readFileSync(
  new URL("../internal/server/product-events.txt", import.meta.url),
  "utf8",
)
  .split("\n")
  .filter((line) => line && !line.startsWith("#"))
  .map((line) => line.split(/\s+/)[1]);
const legacy = [
  "session_resumed",
  "session_forked",
  "skill_imported",
  "memory_shared",
  "skill_shared",
  "plan_shared",
  "session_shared",
  "settings_saved",
  "source_connected",
  "review_decided",
  "artifact_downloaded",
  "public_link_created",
  "public_link_revoked",
  "project_created",
  "project_joined",
];
const quoted = (values) =>
  "(" + values.map((name) => "'" + name + "'").join(",") + ")";
const normalized =
  "if(event IN " +
  quoted(legacy.map((name) => "orka_" + name)) +
  ", substring(event,6),event)";
const actionNames = catalogue.filter(
  (name) =>
    !name.endsWith("_viewed") &&
    !name.startsWith("auth_") &&
    !name.startsWith("desktop_") &&
    !name.startsWith("connector_tool_") &&
    !name.startsWith("sync_registration") &&
    !/_(started|failed|blocked|cancelled|requested)$/.test(name),
);
const pathNames = catalogue.filter(
  (name) =>
    !/^(auth_|release_|health_|admin_|connector_tool_|desktop_|sync_registration)/.test(
      name,
    ),
);
const pathFilter =
  "startsWith(distinct_id,'orka:') AND properties.source IN ('desktop','dashboard') AND (event = '$screen' OR " +
  normalized +
  " IN " +
  quoted(pathNames.concat(["settings_saved", "review_decided"])) +
  ")";
const pathLabel =
  "multiIf(event = '$screen',concat('Screen / ',properties.$screen_name),event='settings_section_viewed',concat('Settings / ',properties.section),event IN ('resource_detail_viewed','resource_list_viewed'),concat(properties.resource_kind,' / ',event)," +
  normalized +
  ")";
const recent =
  "timestamp >= now() - INTERVAL 30 DAY AND startsWith(distinct_id,'orka:') AND properties.source IN ('desktop','dashboard','api','connector')";
const table = (query) => ({
  kind: "DataVisualizationNode",
  display: "ActionsTable",
  source: { kind: "HogQLQuery", query },
});
const insight = (source) => ({ kind: "InsightVizNode", source });
const events = (name) => ({ kind: "EventsNode", event: name, name });
const window30 = { date_from: "-30d" };
const settings = table(
  "SELECT " +
    normalized +
    " AS action, properties.section AS section, properties.resource_kind AS category, properties.enabled AS enabled, properties.from_minutes AS previous_minutes, properties.to_minutes AS new_minutes, properties.setting AS failed_setting, uniq(distinct_id) AS accounts, count() AS occurrences FROM events WHERE " +
    recent +
    " AND startsWith(" +
    normalized +
    ", 'settings_') GROUP BY action, section, category, enabled, previous_minutes, new_minutes, failed_setting ORDER BY occurrences DESC LIMIT 100",
);
const feature = table(
  "SELECT " +
    normalized +
    " AS feature, properties.source AS surface, uniq(distinct_id) AS accounts, count() AS completions FROM events WHERE " +
    recent +
    " AND " +
    normalized +
    " IN " +
    quoted(actionNames) +
    " GROUP BY feature, surface ORDER BY accounts DESC LIMIT 200",
);
const reports = [
  [
    "activation",
    "Desktop onboarding to first sync",
    insight({
      kind: "FunnelsQuery",
      dateRange: window30,
      filterTestAccounts: true,
      series: [
        "onboarding_started",
        "onboarding_selection_confirmed",
        "onboarding_sync_completed",
      ].map(events),
      funnelsFilter: {
        funnelWindowInterval: 7,
        funnelWindowIntervalUnit: "day",
      },
    }),
  ],
  [
    "paths",
    "User paths across desktop and dashboard",
    insight({
      kind: "PathsQuery",
      dateRange: window30,
      filterTestAccounts: true,
      properties: [{ type: "hogql", key: pathFilter }],
      pathsFilter: {
        pathsHogQLExpression: pathLabel,
        stepLimit: 8,
        edgeLimit: 60,
        minEdgeWeight: 1,
      },
    }),
  ],
  ["features", "Successful feature usage by surface", feature],
  [
    "retention",
    "Weekly session resume retention",
    insight({
      kind: "RetentionQuery",
      dateRange: { date_from: "-8w" },
      filterTestAccounts: true,
      retentionFilter: {
        targetEntity: { id: "session_resumed", type: "events" },
        returningEntity: { id: "session_resumed", type: "events" },
        period: "Week",
        totalIntervals: 8,
      },
    }),
  ],
  ["settings", "Settings visits and confirmed changes", settings],
  [
    "collaboration",
    "Sharing, reviews and invitations",
    table(
      "SELECT " +
        normalized +
        " AS action, uniq(distinct_id) AS accounts, count() AS occurrences FROM events WHERE " +
        recent +
        " AND " +
        normalized +
        " IN " +
        quoted(
          catalogue
            .filter((n) =>
              /^(invite_|share_|review_|public_link_|member_)|_shared$/.test(n),
            )
            .concat("review_decided"),
        ) +
        " GROUP BY action ORDER BY occurrences DESC",
    ),
  ],
  [
    "reliability",
    "Desktop outcomes by release",
    table(
      "SELECT properties.app_version AS version, event AS outcome, uniq(distinct_id) AS accounts, count() AS occurrences FROM events WHERE " +
        recent +
        " AND properties.source='desktop' AND event IN " +
        quoted(
          catalogue.filter((n) =>
            /_(failed|blocked|completed|installed)$/.test(n),
          ),
        ) +
        " GROUP BY version, outcome ORDER BY version DESC, occurrences DESC LIMIT 200",
    ),
  ],
  [
    "connectors",
    "Connector use by tool and outcome",
    table(
      "SELECT properties.tool AS tool, event AS outcome, uniq(distinct_id) AS accounts, count() AS observed_calls FROM events WHERE " +
        recent +
        " AND properties.source='connector' AND event IN ('connector_tool_completed','connector_tool_failed') GROUP BY tool, outcome ORDER BY accounts DESC, observed_calls DESC",
    ),
  ],
];
const marker = "Managed by Orka product analytics";
const cred = process.env.POSTHOG_PERSONAL_API_KEY;
const project = process.env.POSTHOG_PROJECT_ID;
const region = process.env.POSTHOG_REGION || "us";
const mode = process.argv[2];
if (!["--plan", "--apply", "--verify"].includes(mode))
  throw Error("Choose --plan, --apply or --verify.");
if (mode === "--plan") {
  console.log(
    JSON.stringify(
      reports.map(([key, name, query]) => ({ key, name, query })),
      null,
      2,
    ),
  );
} else {
  if (
    !/^[1-9][0-9]*$/.test(project || "") ||
    !cred?.startsWith("phx_") ||
    !["us", "eu"].includes(region)
  )
    throw Error(
      "Set POSTHOG_PROJECT_ID, POSTHOG_PERSONAL_API_KEY and POSTHOG_REGION (us or eu).",
    );
  const base = "https://" + region + ".posthog.com";
  const root = "/api/projects/" + project + "/";
  async function api(path, method = "GET", data) {
    const url = new URL(path, base);
    if (url.origin !== base || !url.pathname.startsWith(root))
      throw Error("Unexpected project URL");
    const response = await fetch(url, {
      method,
      redirect: "error",
      signal: AbortSignal.timeout(90000),
      headers: {
        authorization: "Bearer " + cred,
        "content-type": "application/json",
      },
      body: data && JSON.stringify(data),
    });
    if (!response.ok)
      throw Error(method + " " + url.pathname + " returned " + response.status);
    return response.json();
  }
  async function list(path) {
    const rows = [];
    for (let next = root + path; next;) {
      const page = await api(next);
      rows.push(...page.results);
      next = page.next;
    }
    return rows;
  }
  if (mode === "--apply") {
    const description = marker + " / catalogue";
    const matches = (await list("dashboards/")).filter(
      (row) => row.description === description,
    );
    if (matches.length > 1)
      throw Error(
        "Multiple managed dashboards found. Resolve the duplicate before applying.",
      );
    const board =
      matches[0] ||
      (await api(root + "dashboards/", "POST", {
        name: "Product usage",
        description,
      }));
    const { tiles } = await api(root + "dashboards/" + board.id + "/");
    for (const [key, name, query] of reports) {
      const description = marker + " / " + key;
      const owned = tiles
        .map((tile) => tile.insight)
        .filter((row) => row?.description === description);
      if (owned.length > 1) throw Error("Duplicate managed insight: " + key);
      if (!owned.length)
        await api(root + "insights/", "POST", {
          name,
          description,
          query,
          dashboards: [board.id],
        });
      else if (
        !isDeepStrictEqual(owned[0].query, query) ||
        owned[0].name !== name
      )
        await api(root + "insights/" + owned[0].id + "/", "PATCH", {
          name,
          query,
        });
    }
    const verified = await api(root + "dashboards/" + board.id + "/");
    if (
      !reports.every(([key]) =>
        verified.tiles.some(
          (tile) => tile.insight?.description === marker + " / " + key,
        ),
      )
    )
      throw Error("Dashboard verification failed");
    console.log(base + "/project/" + project + "/dashboard/" + board.id);
  } else {
    const counts = await api(root + "query/", "POST", {
      query: {
        kind: "HogQLQuery",
        query:
          "SELECT properties.source AS surface, uniq(distinct_id) AS accounts, count() AS events FROM events WHERE " +
          recent +
          " AND event IN " +
          quoted(actionNames) +
          " GROUP BY surface ORDER BY surface",
      },
    });
    const paths = await api(root + "query/", "POST", {
      query: reports[1][2].source,
    });
    const verification = await api(root + "query/", "POST", {
      query: {
        kind: "PathsQuery",
        dateRange: window30,
        filterTestAccounts: true,
        properties: [
          {
            type: "hogql",
            key:
              recent +
              " AND properties.source IN ('desktop','dashboard') AND event IN " +
              quoted(
                pathNames.filter(
                  (name) =>
                    name.endsWith("_viewed") || actionNames.includes(name),
                ),
              ),
          },
        ],
        pathsFilter: {
          pathsHogQLExpression:
            "if(endsWith(event,'_viewed'), 'Catalogue screen', 'Catalogue feature')",
          stepLimit: 12,
          edgeLimit: 100,
          minEdgeWeight: 1,
        },
      },
    });
    const screenToFeature =
      verification.results?.filter(
        (edge) =>
          Number(edge.value) > 0 &&
          edge.source.endsWith("Catalogue screen") &&
          edge.target.endsWith("Catalogue feature"),
      ) || [];
    if (!Array.isArray(paths.results) || !Array.isArray(counts.results))
      throw Error("Unexpected query result");
    // Return only aggregate evidence. No person IDs or profile properties enter operator logs.
    console.log(
      JSON.stringify(
        {
          days: 30,
          featureCounts: counts.results,
          observedPathEdges: paths.results.length,
          catalogueScreenToFeatureTransitions: screenToFeature.reduce(
            (sum, edge) => sum + Number(edge.value),
            0,
          ),
        },
        null,
        2,
      ),
    );
    if (
      !paths.results.length ||
      !counts.results.length ||
      !screenToFeature.length
    )
      process.exitCode = 2;
  }
}
