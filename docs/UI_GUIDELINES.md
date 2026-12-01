# CNA-DM — UI Guidelines (Modern Dark)

This document defines the visual design tokens, typography, spacing, and interaction rules for the **CNA-DM** Slint interface.

---

## 1. Design Principles

- **Minimal Visual Clutter:** Surface only actionable information; avoid decorative noise.
- **Clear Hierarchy:** Distinguish primary content, secondary metadata, and status indicators at a glance.
- **Consistent Spacing:** Use a strict `4px` / `8px` spatial grid across all views.
- **Native Desktop Behavior:** Predictable window resizing, crisp 1px borders, and responsive hover/focus states.
- **Accessible Contrast:** Maintain WCAG AA contrast (`>= 4.5:1` for normal text, `>= 3:1` for large text and UI controls).
- **Restrained Accent Usage:** Reserve accent colors for primary actions, active navigation, and progress indicators.
- **No Unnecessary Animations:** Prefer subtle, fast state transitions (`<= 120ms`) or instant updates to keep CPU/GPU usage minimal.

---

## 2. Color Tokens (Modern Dark)

| Token | Hex | Usage |
|---|---|---|
| `bg-canvas` | `#0F1115` | Main application background |
| `bg-sidebar` | `#14171D` | Left navigation rail |
| `bg-surface` | `#181C24` | Cards, download rows, panels |
| `bg-surface-hover` | `#1F242E` | Hover state for interactive rows/buttons |
| `bg-input` | `#111419` | Text inputs and search fields |
| `border-subtle` | `#262C36` | Card dividers, input borders, hairlines |
| `border-focus` | `#3B82F6` | Keyboard focus ring and active input border |
| `text-primary` | `#F3F4F6` | File names, headings, primary values |
| `text-secondary` | `#9CA3AF` | Hostnames, sizes, ETA, secondary labels |
| `text-muted` | `#6B7280` | Placeholders, disabled labels |
| `accent-primary` | `#3B82F6` | Primary CTA, active nav indicator, progress fill |
| `accent-hover` | `#2563EB` | Primary button hover |
| `status-success` | `#22C55E` | Completed badge and success indicators |
| `status-warning` | `#F59E0B` | Paused / Retrying badge |
| `status-danger` | `#EF4444` | Failed badge, cancel/delete destructive action |
| `status-info` | `#38BDF8` | Preparing / Queued badge |

---

## 3. Typography

- **Primary UI Font:** System sans-serif (`Inter`, `Segoe UI` on Windows, `Ubuntu` / `Noto Sans` on Linux).
- **Monospace Font (Data Alignment):** System monospace (`JetBrains Mono`, `Consolas`, `DejaVu Sans Mono`) for speeds, byte counts, percentages, and ETAs to prevent horizontal jitter during live updates.

| Role | Size | Weight | Notes |
|---|---|---|---|
| Page Title | `20px` | SemiBold (`600`) | Top header of each view |
| Section Heading | `14px` | SemiBold (`600`) | Dashboard cards & settings groups |
| Body / File Name | `13px` | Medium (`500`) | Single-line ellipsis truncation |
| Metadata / Subtitle | `12px` | Regular (`400`) | Hostname, size, state label |
| Numeric Telemetry | `12px` | Medium (`500`) | Tabular / monospace alignment |
| Badge / Tag | `11px` | SemiBold (`600`) | Compact pill label |

---

## 4. Spacing & Layout

- **Base Grid:** `4px` unit; standard gaps are `8px`, `12px`, `16px`, and `24px`.
- **Sidebar Width:** `224px` fixed on standard desktop widths, collapsible or compact on narrower windows.
- **Minimum Window Size:** `960px × 640px` (default `1120px × 720px`).
- **Card / Row Padding:** `12px` vertical, `16px` horizontal.
- **Border Radius:** `6px` for buttons and inputs; `8px` for cards and download rows; `999px` for progress bars and status badges.
- **Progress Bar Height:** `6px` track (`#262C36`) with rounded fill (`accent-primary`).

---

## 5. Navigation & Views

Main sidebar items (ordered):
1. **Dashboard** — Active downloads, aggregate speed, completed count, queue status, recent activity.
2. **Downloads** — All active and queued downloads with full controls.
3. **Queue** — Ordered pending downloads.
4. **Completed** — Finished downloads with Open File / Open Folder actions.
5. **Failed** — Failed or cancelled downloads with error details and Retry/Remove actions.
6. **Settings** — Default download directory, max concurrent downloads, connection timeout, retry policy.

---

## 6. Interaction Rules

- **Coalesced Updates:** UI models update at a fixed, bounded cadence (e.g., every `100ms–250ms`) rather than per network packet.
- **Context-Aware Actions:**
  - `Downloading` / `Preparing`: show **Pause** and **Cancel**.
  - `Paused` / `Failed`: show **Resume** / **Retry** and **Cancel** / **Remove**.
  - `Cancelled`: show **Remove** only.
  - `Completed`: show **Open File** and **Open Folder**.
- **Long Strings:** File names and URLs must truncate cleanly with ellipsis (`...`) without pushing action buttons off-screen.
- **Keyboard Accessibility:** All primary actions and navigation items must support Tab navigation and visible focus rings (`border-focus`).
- **Zero Blocking:** Clicking any button dispatches a non-blocking command to the Application layer; the UI never freezes waiting for disk or network I/O.
