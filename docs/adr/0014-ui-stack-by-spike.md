# ADR 0014: Choose the UI stack by a spike at M2

Status: Accepted (process), 2026-12-19. The stack itself is decided by a later ADR.

## Context
Candidates (versions checked 2026-12-18): Tauri 2.13 (system webview, strict CSP and isolation model), GPUI 0.3 (native, built for a code view, pre-1.0 with breaking releases), Slint 1.19 (native, AccessKit). The core and the CLI do not depend on this choice.

## Options
1. Pick one now.
2. Run a 2-day throwaway spike of Tauri and GPUI at the start of M2, then decide.

## Decision
Option 2. The spike renders the same 5,000-line annotated diff with keyboard navigation in both. It measures scroll, input latency and VoiceOver behavior. Pass criteria are fixed before the spike: VoiceOver reads a hunk line together with its class label, and a key reaches every hunk. Spike code lives on a throwaway branch and is never merged.

UI requirements: encode status with a glyph or label as well as color, with a palette checked for deuteranopia and protanopia. Support VoiceOver on macOS. Linux screen-reader support is best effort and reported in the M2 evidence. Follow OS light and dark, plus a high-contrast variant. Keys are arrows and Tab.

## Consequences
M2 starts two days later. A webview stack needs a strict CSP, a minimal capability set and HTML sanitizing (I3).

## Undo
Not applicable. The spike only informs the later ADR.
