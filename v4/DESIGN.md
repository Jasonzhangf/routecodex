---
version: alpha
name: RouteCodex V4 Workbench Design System
description: Dense, flat, neutral-first observability workbench for RouteCodex V4, inheriting the global DESIGN.md baseline.
colors:
  primary: "#eceef0"
  on-primary: "#0d0f11"
  background: "#0d0f11"
  surface: "#14171a"
  surface-raised: "#1b1f24"
  outline: "#252a30"
  outline-strong: "#3b434c"
  text: "#eceef0"
  text-muted: "#9aa1aa"
  selection: "#25282b"
  selected-strong: "#2c3034"
  accent: "#7fa8cc"
  focus: "#9ec0df"
  success: "#63c79b"
  warning: "#e0b35e"
  danger: "#ee8178"
  info: "#86b8dc"
  waiting: "#c0a2e6"
  neutral: "#858d96"
typography:
  page-title:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 20px
    fontWeight: "680"
    lineHeight: 1.25
  section-title:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 15px
    fontWeight: "650"
    lineHeight: 1.3
  row-title:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 13.5px
    fontWeight: "600"
    lineHeight: 1.3
  row-meta:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 11.5px
    fontWeight: "500"
    lineHeight: 1.35
  body-message:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 14px
    fontWeight: "400"
    lineHeight: 1.48
  micro:
    fontFamily: "-apple-system, BlinkMacSystemFont, SF Pro Text, PingFang SC, Segoe UI, sans-serif"
    fontSize: 11px
    fontWeight: "500"
    lineHeight: 1.3
  mono:
    fontFamily: "SF Mono, ui-monospace, Menlo, Consolas, monospace"
    fontSize: 12.5px
    fontWeight: "400"
    lineHeight: 1.45
rounded:
  sm: 6px
  md: 7px
  lg: 8px
  xl: 10px
  pill: 999px
spacing:
  xxs: 2px
  xs: 4px
  sm: 6px
  md: 8px
  lg: 12px
  xl: 16px
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.on-primary}"
    typography: "{typography.row-title}"
    rounded: "{rounded.sm}"
    padding: 6px 10px
    height: 30px
  selected-row:
    backgroundColor: "{colors.selection}"
    textColor: "{colors.text}"
    typography: "{typography.row-title}"
    rounded: "{rounded.sm}"
    padding: 6px 8px
  flat-card:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.text}"
    typography: "{typography.body-message}"
    rounded: "{rounded.md}"
    padding: 10px 12px
  status-success:
    backgroundColor: "{colors.success}"
    textColor: "{colors.on-primary}"
    typography: "{typography.micro}"
    rounded: "{rounded.sm}"
    padding: 2px 6px
  status-warning:
    backgroundColor: "{colors.warning}"
    textColor: "{colors.on-primary}"
    typography: "{typography.micro}"
    rounded: "{rounded.sm}"
    padding: 2px 6px
  status-danger:
    backgroundColor: "{colors.danger}"
    textColor: "{colors.on-primary}"
    typography: "{typography.micro}"
    rounded: "{rounded.sm}"
    padding: 2px 6px
  status-neutral:
    backgroundColor: "{colors.neutral}"
    textColor: "{colors.on-primary}"
    typography: "{typography.micro}"
    rounded: "{rounded.sm}"
    padding: 2px 6px
---

## Overview

RouteCodex V4 WebUI is a read-only runtime observability workbench for inspecting listeners, provider health/concurrency/rotation windows, route tiers, recent sanitized request events, and sealed ontology tables. It strictly inherits the global flat neutral baseline.

## Colors

Dark theme defaults to `{colors.background}` (`#0d0f11`), `{colors.surface}` (`#14171a`), and `{colors.surface-raised}` (`#1b1f24`) separated by 1px `{colors.outline}` (`#252a30`) borders. Selected navigation rows use neutral `{colors.selection}` (`#25282b`) without colored fills or sidebars.

Isomorphic light theme tokens (`[data-theme="light"]`):
- background `#f5f5f2`, surface `#ffffff`, surface-raised `#f0f0ec`
- outline `#e2e2dc`, outline-strong `#c8c8c0`
- text `#1a1c1e`, text-muted `#656b72`, accent `#3f6f95`, focus `#3f6f95`
- selection `#e7e8ea`, selected-strong `#dfe1e4`

## Typography

Functional text stays at or above `11px` (`micro` 11px, `row-meta` 11.5px, `mono` 12.5px, `row-title` 13.5px, `section-title` 15px, `page-title` 20px). Tabular numerals align counts, ports, and latencies.

## Layout & Elevation

- 240px left sidebar on desktop collapsing into a flat drawer at `<= 768px` (zero horizontal overflow at `390px`).
- 44px topbar with view title, search filter, refresh controls, and theme switch.
- Pure flat elevation: zero `box-shadow`, zero gradients, zero `backdrop-filter`, zero hover translate/scale/brightness.
- Compact 4px spacing scale with 6px/7px/8px/10px radii.

## Components

- Overview KPI cards: flat `surface` background, 1px `outline` border, 7px radius, tabular numbers.
- Data tables: compact 6px 10px cells, 1px row dividers, monospace IDs/ports/latencies, semantic status badges.
- Read-only guarantee: no API keys, bearer tokens, or request/response bodies are ever exposed or rendered.
