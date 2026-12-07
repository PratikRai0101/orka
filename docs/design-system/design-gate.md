# The design gate

An interface change earns trust by passing checks, not by waiting for one person to look at it. The design owner's attention is kept for decisions that change what Orka is.

## Tiers

Decide the tier before designing. When two apply, the higher letter wins.

| Tier | The change                                                                                                                                                                                                     | What happens                                                                                                                                   |
| ---- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| A    | Uses only existing tokens and components, and every check below passes                                                                                                                                         | Ready for review. No design sign-off needed                                                                                                    |
| B    | Passes the checks and adds a screen, dialog or state from existing components, or rewords a primary action, status or error                                                                                    | Ready for review, with a short design note and before and after captures. No design sign-off needed; the design owner reads the note afterward |
| C    | Adds or changes a token, adds a shared component or interaction pattern, changes a shared control's default look, touches onboarding or sign-in, adds copper or any color in a new place, or raises a baseline | The design owner decides. Bring one recommendation, with alternatives built and captured when the choice is about appearance                   |

State the tier and the reason in the pull request.

## The checks

These run in CI with every other test.

| Check          | Command                                             | Fails when                                                                                                                                                                                                                                                                                         |
| -------------- | --------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Lint           | `npm run lint`                                      | A file breaks a renderer rule, such as importing a dialog or menu primitive directly                                                                                                                                                                                                               |
| Literal values | `npm test` (`tests/design-literals.test.ts`)        | A renderer stylesheet or TSX file gains a tracked literal or adds another occurrence of one already recorded. The stylesheet check covers colors, radii, font sizes, font families, shadows, timings, glass and `!important`.                                                                      |
| Rendered audit | `npm run test:ui` (`tests/ui/design-audit.spec.ts`) | Home, Memories, Skills, Settings or the sync menu, at 1160x800 or 900x640, renders a color, font size, font, radius or shadow that is not a token, a gradient with a color that is not a token, or glass; gains a target under 24px; or overflows the document or workspace horizontally           |
| State gate     | `npm run test:ui` (`tests/ui/state-gate.spec.ts`)   | A listed state stops opening, renders a value outside the design system, or loses a behavior it had: a dialog loses its name, window fit, Escape close or focus return; a modal lets Tab leave; a listed error loses its heading or retry; a loading state loses its skeleton or usable navigation |

The rendered audit compares computed styles with the tokens declared in `apps/mac/src/design-system.css` and the configured app font. It checks normal element styles in the listed fixtures at rest. For each screen and size it records distinct off-token values and identifies undersized targets by label.

The baselines record existing exceptions. The static gate keys each occurrence by value and source path. When a file moves, move its existing baseline entries with it. The browser checks compare findings for each listed screen or state and size.

## The state list

Regressions hide in the states nobody opens by hand: a dialog at the smallest window, an empty list, a failed load. `tests/ui/state-gate.spec.ts` holds a list of such states. Each entry says how to reach its dialog, empty, error or loading state with the existing fixtures. Dialog entries identify their trigger and whether the surface traps keyboard focus. CI opens every one at both window sizes.

It starts with dialogs and confirmations and with empty, loading and error states. When you add or change a dialog or one of those states, add it to the list in the same change. The state gate covers the entries in that list.

When an error offers a recovery action alongside usable content, give it a
distinct surface and visible separation from that content. Exercise the failure
in the state gate and check that the recovery action is reachable. Include the
error state in the design captures at both window sizes.

## Updating a baseline

Lowering a baseline is always welcome: after removing literals or fixing a small target, record it so the gain is kept.

```sh
ORKA_DESIGN_BASELINE=write npx tsx --test tests/design-literals.test.ts
ORKA_DESIGN_BASELINE=write npx playwright test tests/ui/design-audit.spec.ts tests/ui/state-gate.spec.ts --workers=1
```

Raising a baseline means the product now has a value outside the design system. That is a Tier C change. Say why in the pull request.

## What the checks cannot see

Review hierarchy, alignment, wording and visual states such as hover and keyboard focus against [the style guide](style-guide.md). They also run in a browser with a simulated native side, so window chrome, the menu-bar panel and anything the real macOS app draws are not covered.

When review still has to correct the design of a change that passed, close the gap at the highest level that works: a token, a lint rule, an audit check, a spec, and only last a sentence in the guide.
