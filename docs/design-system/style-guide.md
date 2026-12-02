# Orka style guide

This is the opinionated guide for anything a person sees in the Orka desktop app. It exists so a contributor or an agent can design and ship interface work with confidence, and so a reviewer can say "this is not Orka" with a rule to point at.

Exact values live in `apps/mac/src/design-system.css` and the other files in this folder. When this guide and source disagree, source wins and this guide needs fixing. The website, Docs and Dashboard are separate surfaces with their own guidance and are not covered here.

How a change is checked is in [the design gate](design-gate.md).

## What is decided and what is not

Orka is early, and its identity is expected to change. Read every rule with this table in mind.

| Part                         | Status                                                                                                                                                                                       |
| ---------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The ten rules below          | Decided. Enforced now                                                                                                                                                                        |
| The one-line idea            | Not decided. The line below is a placeholder until the brainstorm                                                                                                                            |
| The brand accent hue         | Decided on 1 December 2026: verdigris, a muted blue-green. Copper sat too close to Claude and Raycast. The code still holds copper until the tokens are changed in their own reviewed change |
| A serif for website headings | Undecided                                                                                                                                                                                    |
| A light theme                | Planned for all three surfaces, with no date                                                                                                                                                 |

The design owner decides changes to any row of this table.

## The idea (placeholder)

**Orka is an instrument, not a billboard.** People keep it open all day beside the tools they think in. It should read like a well-made gauge: quiet until something needs you, exact when it speaks.

Do not build on this line as if it were settled. Build on the rules.

## The roles

Rules name roles, not colors, so they hold in a dark theme today and a light theme later. Each role maps to tokens per theme.

| Role           | What it is                             | In the dark theme today                                          |
| -------------- | -------------------------------------- | ---------------------------------------------------------------- |
| Base surfaces  | The page and the two steps above it    | Neutral near-black, three tones                                  |
| Primary action | The one thing to press                 | Pearl, a warm off-white                                          |
| Brand accent   | The one brand color                    | Verdigris (decided; the tokens still hold copper until migrated) |
| Status colors  | Success, failure, warning, information | Green, red, amber, blue, each as text on its own tinted surface  |
| Hairline       | The one dividing line                  | A single gray                                                    |

The same roles do different jobs on each surface.

|                | Desktop and Dashboard                          | Website                                                            |
| -------------- | ---------------------------------------------- | ------------------------------------------------------------------ |
| Job            | Be read all day                                | Be understood in five seconds                                      |
| Brand accent   | Rare. Live progress and a few accents          | The primary action and the brand moments                           |
| Primary action | The primary action color                       | The brand accent, with the primary action color as the alternative |
| Type           | Compact                                        | Editorial, with large display type                                 |
| Motion         | Only in response to the person or to real work | May stage a reveal once                                            |

## What makes it Orka

Each line is a rule and the common alternative it rejects. The products Orka must not be mistaken for are **Raycast** and **Claude**. Sitting near Linear in density and restraint is fine; its indigo and purple accents and glow are not.

1. **One brand accent, never indigo or purple.** No indigo, violet or blue as a brand or accent color, and no glow. Blue exists only as a status color. The accent is verdigris, decided on 1 December 2026. Verdigris is not a status color: keep it clearly apart from the status green.
2. **The primary action is the strongest contrast on screen, and it is not pure white or pure black.** One primary action per view.
3. **Untinted base surfaces.** Warmth or coolness comes from the accent and the primary action, never from tinted grays.
4. **No glass.** No blur or translucency on any surface, except the native macOS menu-bar panel. Gradients are allowed. Build them from tokens.
5. **Tone before lines.** Group by surface tone and spacing. Hairlines appear inside lists and tables and at structural edges, not around every card.
6. **Color means state.** Status colors appear only to report status. They never decorate.
7. **One typeface in the app.** Inter for everything a person reads on Desktop and Dashboard, including paths, counts and steps. IBM Plex Mono only for code and identifiers. The website's heading typeface is undecided.
8. **Soft corners with a scale.** Radius comes from the scale and grows with the size of the thing. Controls are not pills and not squares.
9. **Nothing moves unless something happened.** Motion answers an action or shows real work. No idle loops, no decorative entrances in the app. Reduced motion is always honored.
10. **Say what happened.** Copy is short, plain and specific. A label reports the outcome the system acknowledged, not the one hoped for. No slogans, no exclamation marks, no emoji.

## Non-negotiables on every surface

- Use tokens. A literal color, radius, font size, shadow or duration in new code is a defect.
- Reuse the existing component before writing a new one.
- Every interactive element has an accessible name that contains its visible text, a visible keyboard focus state, and a target of at least 24 by 24 pixels.
- Every screen works at its smallest supported size without horizontal scrolling.
- Every state the change can reach is designed: empty, loading, populated, long content, error with a way out, and busy.
- Build for the dark theme today. Do not hard-code an assumption that the surface is dark: take colors from role tokens so a light theme can replace their values.

## How rules are enforced

Each rule below ends with a tag naming what checks it. Prefer rules with the first three; a rule only a person can check will eventually be broken.

- `[lint]` fails `npm run lint`.
- `[test]` fails `tests/design-literals.test.ts`, which checks specific literal style values against a baseline by source path.
- `[audit]` fails `tests/ui/design-audit.spec.ts`, which measures rendered screens against the tokens.
- `[spec]` is exercised by a Playwright spec in `tests/ui`.
- `[review]` is judged in review, against this guide.

# Desktop

The desktop is the instrument. A person has it open for hours next to their editor. The measure of a screen is how little attention it takes to answer "what changed, and does anything need me?"

## Color

| Role                                     | Token                                                       | Value                                      |
| ---------------------------------------- | ----------------------------------------------------------- | ------------------------------------------ |
| Window behind the canvas                 | `surface-primary`                                           | `#0a0a0a`                                  |
| Canvas, cards, grouped content           | `surface-secondary`                                         | `#121212`                                  |
| Raised or hovered fill, tertiary buttons | `surface-tertiary`                                          | `#1c1c1c`                                  |
| The one hairline                         | `border-default`                                            | `#252525`                                  |
| Text, four steps                         | `text-primary`, `-secondary`, `-tertiary`, `-disabled`      | `#f2f2f2`, `#b5b5b5`, `#999999`, `#626262` |
| Primary action                           | `action-solid`                                              | `#f2eeeb` (pearl)                          |
| Brand                                    | `brand-copper` and its deep and light steps                 | `#c4865a`                                  |
| Status                                   | `green`, `red`, `amber`, `blue`, each `-text` on `-surface` | text on a 12% fill                         |

- Orka is dark today and a light theme is planned. Take every color from a role token, so a light theme can replace the values. Never assume the surface is dark.
- Use only these tokens for color. `[test]` `[audit]`
- Three surfaces is the whole depth model. Use spacing or the hairline to separate groups at the same level. `[review]`
- One primary action per view, in the primary action color (pearl today). Everything else is secondary or tertiary. `[review]`
- The brand accent is rare on the desktop. It is verdigris, decided on 1 December 2026; the tokens still hold copper until they are migrated, so always use the accent tokens and never a literal of either hue. It appears in live sync progress, the Primary Brand button and diff highlights. Adding it anywhere else is a decision for the design owner. `[review]`
- Status color reports state only: a sync result, a conflict, a failure. Never use it to make a section look lively. `[review]`
- Gradients are allowed. Build every color stop from a token. `[test]` `[audit]`
- No glass: no blur or translucency behind a surface. `[test]` `[audit]`
- Hover is `state-hover` and pressed is `state-pressed`, white at 6% and 10%. Use those tokens for hover and press feedback. `[review]`

## Type

Inter Variable for everything. IBM Plex Mono for code and identifiers only. The full scale is in `docs/design-system/typography.md`.

- 14px is the default. 12px for supporting text. 10px only for compact metadata. There is no 9, 11, 13 or 15. `[test]` `[audit]`
- Use a named text style to set size, weight, line height and letter spacing together. `[review]`
- Three weights: 400, 500, 600. Headings are 600, labels 500, body 400. `[review]`
- Page titles, navigation and resource titles are `label-sm` (14px medium), not a large heading. The app does not shout its own section names. `[review]`
- Paths, counts and steps stay in Inter. Mono is not a way to look technical. `[audit]`
- Formatted Markdown reads at 16px with a 68 character line. `[review]`

## Shape and depth

| Token            | Value | For                                       |
| ---------------- | ----- | ----------------------------------------- |
| `radius-detail`  | 4px   | Tags, keys, small nested pieces           |
| `radius-control` | 9px   | Inputs, search, selectors, medium buttons |
| `radius-surface` | 12px  | Cards, popovers, the workspace canvas     |
| `radius-list`    | 15px  | The Settings source-folder list           |
| `radius-overlay` | 16px  | Dialogs and large floating panels         |
| `radius-full`    | pill  | Avatars, status dots                      |

- Radius comes from this scale and grows with the size of the object. Buttons are 10, 9 and 8px for large, medium and small. `[test]` `[audit]`
- An icon button is a rounded square, never a circle. `[review]`
- Fields are flat fills with no resting border. Hover changes the fill. Focus shows the muted 1px outline with a 2px offset. `[review]`
- Shadows come from the four shadow tokens and belong to things that float: the workspace, modals, drawers, tooltips. A card in the page has no shadow. `[test]` `[audit]`

## Layout

- Supported sizes are 1160 by 800 and the 900 by 640 minimum. The screens and states listed in the gate are exercised at both sizes. `[audit]` `[spec]`
- No horizontal scrolling at either size. `[audit]`
- The sidebar holds navigation, then the update card, quick access, Settings and the project picker at the bottom. Do not move the project picker to the top or add a title strip. `[review]`
- The header is 52px. Reading content is capped at 870px wide. `[review]`
- Controls in a toolbar align to the right edge and keep their place across All, empty and filtered states. `[spec]`
- Long names truncate with an ellipsis and keep the full name available on hover and to assistive technology. `[review]`

## Components

- `Button` and `IconButton` for every action. Medium (36px) by default, small (32px) in toolbars and lists, large (40px) for a prominent action with room. `[review]`
- An action is identifiable at rest. Do not hide a real action as plain text because it looks quieter. `[review]`
- Dialogs go through `Modal` or `Drawer`. `[lint]` Menus, popovers and selects reuse the existing ones. `[review]`
- Icons are Lucide, drawn in the current text color, 16px in a 20px box for medium and large controls and 14px in 18px for small. Align them optically, not only by their box. `[review]`
- A dialog that changes step keeps its frame, title and action anchors still. Long detail scrolls inside. `[review]`
- The menu-bar panel is the one exception to the no-glass rule: native translucent glass, compact, with a direct sync action. `[review]`

## States

Every state a change can reach is part of the design.

- **Loading:** the softly blurred skeleton and fade. Keep the header and navigation usable. Keep confirmed content readable during a refresh. No "Loading..." prose. `[spec]` `[review]`
- **Empty:** say what belongs here and offer the one action that fills it. `[review]`
- **Error:** the cause, the draft or selection kept, and a control that recovers, all visible without scrolling at 900 by 640. `[spec]` `[review]`
- **Busy:** a locked surface holds against Escape, outside clicks, Tab and focus leaving. `[spec]`
- **Hover and press:** no size or position change. `[review]`
- **Focus:** always visible on keyboard focus. `[review]`

## Motion

- Controls ease in 160ms, press in 100ms, popovers leave in 120ms, with the control curve from the tokens. `[test]`
- Motion answers an action or shows real work. The accent sweep runs only while a sync runs. `[review]`
- Reduced motion is honored everywhere. `[review]`
- A panel that grows with progress may expand smoothly. A dialog may not jump. `[review]`

## Copy

- Short, plain, specific. Name the thing and the outcome: "Queued to share", not "Success!". `[review]`
- A label claims only what the native side acknowledged. Queued, sent for approval and shared are different words for different facts. `[spec]` `[review]`
- No slogans, exclamation marks or emoji. No internal names: profiles, command names and error codes stay out of the interface unless the person needs them to act. `[review]`
- A menu item that opens a dialog ends with an ellipsis: "Share with team…". `[review]`
- Visible text is part of the accessible name. A button that shows "Pending 16" includes that text in its accessible name. `[review]`

## Known gaps

These existed when the gate was introduced. They are the baseline, not permission to add more.

- The sync status button's accessible name does not contain its visible text.
- An 8px radius is used by the small button and the sidebar selection highlight but has no token.
- Row title buttons and a few controls are under 24px tall.
- About 36 literal colors remain in component CSS outside `design-system.css`.
