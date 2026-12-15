# Backtest the memory decision policies

Run the Go memory planner on the same inputs for each policy. The `owner` policy uses the product resolver. An unresolved result counts as deferred. The service retains both alternatives without prompting an owner. The `current` argument reproduces the preceding three-choice policy for comparison. The `shadow` argument runs the original four-choice experiment. The owner policy also evaluates unequal additions at the same position, which earlier policies concatenated. The replay process writes no Orka data.

The live run needs the same JEV credential the API uses (`JEV_API_KEY`, or `TYPESAFE_API_KEY`). Execute from the API checkout with that credential in the environment. The frozen files in this directory contain synthetic text.

```sh
go build -o /tmp/orka-decision-replay ./tests/acceptance/decision-replay
for corpus in memories updates; do
  for policy in current owner shadow; do
    /tmp/orka-decision-replay -policy "$policy" \
      < "tests/acceptance/decision-replay/$corpus.jsonl"
  done
done
```

The 36 presentations in `memories.jsonl` cover 16 edits in both orders and four deterministic controls. Ten presentations have no acceptable automatic result. The 24 cases in `updates.jsonl` cover corrections, exceptions, mixed scopes and incompatible claims. These two authored challenges measure performance against the specified policy. Neither estimates the production conflict mix.

Each input has base, current and incoming text and an array of acceptable exact output documents. An empty array means the product should hold the edit. The historical output field `RequiredHuman` counts these labeled inputs. `Deferred` counts actual holds, including answerable cases where the resolver abstained. Neither field counts prompts. The runner passes only the three input documents to the planner and compares the resulting document with the acceptable outputs. The provider never receives expected outputs. Results include correct and incorrect automatic choices, deferrals, provider failures and the number of automatic decisions on must-hold cases. `ProviderBatches` counts calls to the resolver. Its nearest-rank median and p95 latency include permitted retries and, for intermediate owner-policy scores, verification with the text order reversed. A run with provider failures exits unsuccessfully after printing its counts.

Historical replay can use the same reader on an authorized host. The historical accepted file is a reference for agreement. A previously accepted file alone cannot establish human intent. Only run on private data already eligible for the designated JEV service under the project's provider policy.
