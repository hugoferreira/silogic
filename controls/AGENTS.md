# `silogic-controls`

Theme constants and compact toolbar, panel, and dialog widgets for the app,
built on `logicraft-ui`.

| File | Contents |
| --- | --- |
| [src/lib.rs](src/lib.rs) | `Command`, `Toolbar`, and layout helpers; re-exports from `logicraft-ui` |
| [src/theme.rs](src/theme.rs) | Surface, text, and state colors; `install_dark` |
| [src/icons.rs](src/icons.rs) | App-specific icons |

## Rules

- **`logicraft-ui` is pinned by Git revision** with the `neutral-palette`
  feature in [Cargo.toml](Cargo.toml). Change the revision only as a
  deliberate upgrade, and keep
  [../licenses/logicraft-ui/](../licenses/logicraft-ui/NOTICE.md) current.
- **App code takes colors from `theme`.** Add a named constant here before
  using a new color in more than one place.
- **A control keeps its size across hover and selection states**, so
  neighbors do not move. The app tests this in `src/ui.rs`.
- A shared-control change can alter every screen. Compare a
  `--screenshot` render before and after; see
  [../docs/dependency-adoption.md](../docs/dependency-adoption.md) for the
  earlier byte-identical check.
