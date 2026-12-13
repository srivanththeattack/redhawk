# Legacy renderer

Frozen copy of the Electron GUI components and hooks. Not built, not imported,
not type-checked. Kept only as a porting reference.

The following were deliberately removed before this snapshot was moved here, so
some imports in these files will not resolve:

- team panel and collaboration wiring
- split panes
- settings panel
- theme picker
- kill-chain bar
- scan store and `useScan` hook

The supported interface is the Rust TUI in `tui/`.
