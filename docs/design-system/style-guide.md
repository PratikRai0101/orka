# Orka style guide

Use this guidance for desktop design review alongside the [design gate](design-gate.md). Exact values live in [the token stylesheet](../../apps/mac/src/design-system.css) and shared components. Dashboard and website have their own design systems.

## What is decided and what is not

**Verdigris, a muted blue-green, was approved as the brand accent on December 1, 2026.** The existing accent tokens still render copper until the separately reviewed token migration. Use the accent tokens and keep the accent visually distinct from status green. New placements or a change to the accent require a design-owner decision. The one-line product idea and serif website headings are undecided. A light theme is planned without a fixed date.

## Color

Use neutral, untinted base surfaces and group by tone and spacing. Use hairlines inside lists or at structural edges. Use one primary action per view and give it the strongest contrast through the pearl action token. Reserve the brand accent for live sync progress, the Primary Brand button and diff highlights. Use status colors to report status. Build gradients from tokens and keep the desktop opaque except for the native macOS menu-bar panel. Use semantic roles so a future theme can replace the values.

## Type

Use Inter for readable UI, including paths, counts and steps. Use IBM Plex Mono for code and identifiers. Use named styles to keep size, weight, line height and spacing together. Keep page, navigation and resource headings quiet.

## Shape and depth

Choose radius and depth from shared tokens. Use small radii for details, control radii for controls, and larger radii for surfaces and overlays. Keep icon buttons rounded squares and shadows on floating surfaces. Visible keyboard focus and token-based hover/press treatments apply to filled controls too.

## Layout

Check the 1160 × 800 desktop, which is also the minimum window size, without horizontal scrolling. Keep the project picker at the bottom of the sidebar and controls aligned across collection states. Truncate long names while preserving access to the full name.

## Components

Reuse shared buttons, fields, menus, dialogs and loading treatments. Choose the button size for its placement and keep actions identifiable at rest. Align icons optically. A dialog that changes steps keeps its frame, title and action anchors stable while long content scrolls inside. A menu-bar progress panel may expand smoothly.

## States

Design empty, loading, populated, long-content, error and busy states. Keep confirmed content and navigation usable during refresh. Error states identify the cause, preserve the draft or selection and show recovery. Busy modals maintain focus and guard dismiss actions. Preserve visible keyboard focus and a target of at least 24 × 24 pixels. Include the visible text in the accessible name.

## Motion

Motion responds to actions or real work. Keep sizes stable on hover and press. Use existing timing tokens and honor reduced motion.

## Copy

Use plain, specific copy for the acknowledged outcome. Distinguish queued, submitted for approval and shared. Use an ellipsis for a menu command that opens a dialog. Omit slogans, exclamation marks, emoji and terminology the person does not need.
