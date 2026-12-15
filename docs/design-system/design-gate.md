# The design gate

## Tiers

Decide before designing. Use the highest tier that applies and state it with the reason in the pull request.

- **A** uses existing tokens and components and passes the checks below. It is ready for review without design sign-off.
- **B** adds a screen, dialog or state using existing components, or rewords a primary action, status or error. Include a short design note and before/after captures. It is ready for review without design sign-off. The design owner reads the note afterward.
- **C** covers new or changed tokens, new shared components or interaction patterns, changes to shared control defaults, onboarding or sign-in, use of the accent or any color in a new place, and raised design baselines. The design owner decides. Bring one recommendation and build and capture alternatives for appearance choices.

## The checks

Run `bun lint`, `bun test` and `bun run test:ui`. The [literal check](../../tests/design-literals.test.ts) covers values that should come from tokens. The [rendered audit](../../tests/ui/design-audit.spec.ts) and [state gate](../../tests/ui/state-gate.spec.ts) cover the listed fixtures at 1160 × 800, the default and minimum window size.

## The state list

Add every new or changed dialog, confirmation, empty, loading or error state to the [state gate](../../tests/ui/state-gate.spec.ts). Give it the trigger and applicable focus behavior.

When an error offers a recovery action alongside usable content, give it a
distinct surface and visible separation from that content. Exercise the failure
in the state gate and check that the recovery action is reachable. Include the
error state in the design captures at both window sizes.

## Updating a baseline

Lower a baseline when removing an exception. Move static baseline entries when their source file moves. Raising a baseline is Tier C and needs a reason in the PR.

```sh
ORKA_DESIGN_BASELINE=write bun test tests/design-literals.test.ts
ORKA_DESIGN_BASELINE=write bunx playwright test tests/ui/design-audit.spec.ts tests/ui/state-gate.spec.ts --workers=1
```

## What the checks cannot see

Review hierarchy, alignment, wording, hover, focus, and motion against the [style guide](style-guide.md). Browser fixtures represent the renderer. Use the applicable [native checks](../verification.md) for window chrome, the menu-bar panel and other native behavior.
